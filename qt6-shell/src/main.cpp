// Qt6 壳入口：一个 QWebEngineView + QWebChannel，加载与 WebKit 壳同一份 Svelte bundle。
//
// 与 Linux WebKit 壳的关系：两者是**同一份前端的两个宿主**。前端
// `src/lib/bridge/index.ts` 会按 `window.qt.webChannelTransport` 是否存在自动选
// QtBridge，所以这里只要把 QWebChannel 注入好、对象注册成 `hostBridge` 即可。
//
// 尚未完成的部分（明确标注，不假装）：
// - `play_open`：Rust host_api 会返回 not implemented。视频面需要 libmpv 以
//   Qt widget 的 winId 嵌入，属于 S2-D 的平台后端，不在壳层伪造。
// - 透明洞合成：需要 RGBA visual + 透明页面，与 Linux WebKit 壳同一待办。
#include "host_bridge.h"

#include <QApplication>
#include <QByteArray>
#include <QCoreApplication>
#include <QDir>
#include <QFile>
#include <QFileInfo>
#include <QUrl>
#include <QWebChannel>
#include <QWebEnginePage>
#include <QWebEngineScript>
#include <QWebEngineScriptCollection>
#include <QWebEngineSettings>
#include <QWebEngineView>
#include <QWidget>

#include <cstdio>

namespace {

// qwebchannel.js 是 Qt 自带的资源，必须在文档创建时注入，
// 否则 bundle 里的 createBridge() 看不到 window.QWebChannel。
QString webChannelJs()
{
    QFile f(QStringLiteral(":/qtwebchannel/qwebchannel.js"));
    if (!f.open(QIODevice::ReadOnly)) {
        std::fprintf(stderr, "[fluxhub] qwebchannel.js not found in Qt resources\n");
        return {};
    }
    return QString::fromUtf8(f.readAll());
}

// bundle 位置：命令行参数 > 源码树相对路径 > 可执行文件同级。
QString resolveBundle(int argc, char **argv)
{
    if (argc > 1) {
        return QString::fromLocal8Bit(argv[1]);
    }
    const QStringList candidates{
        QStringLiteral("src-tauri/assets/index.html"),
        QStringLiteral("../src-tauri/assets/index.html"),
        QDir(QCoreApplication::applicationDirPath()).filePath(QStringLiteral("index.html")),
    };
    for (const QString &c : candidates) {
        if (QFileInfo::exists(c)) {
            return c;
        }
    }
    return candidates.first();
}

} // namespace

int main(int argc, char **argv)
{
    QApplication app(argc, argv);
    app.setApplicationName(QStringLiteral("FluxHub"));
    app.setApplicationVersion(QStringLiteral(FLUXHUB_VERSION));

    const QString bundle = resolveBundle(argc, argv);
    if (!QFileInfo::exists(bundle)) {
        std::fprintf(stderr, "[fluxhub] bundle not found: %s\n", qPrintable(bundle));
        std::fprintf(stderr, "[fluxhub] run `npm run build` first, or pass the html path\n");
        return 2;
    }

    QWebEngineView view;
    view.setWindowTitle(QStringLiteral("FluxHub"));
    view.resize(1120, 760);

    QWebEnginePage *page = view.page();
    QWebEngineSettings *settings = page->settings();
    // bundle 是本地单文件，但播放/图源会访问远程地址，必须放行。
    settings->setAttribute(QWebEngineSettings::LocalContentCanAccessRemoteUrls, true);
    settings->setAttribute(QWebEngineSettings::JavascriptEnabled, true);

    // 透明洞模式：显式开关，避免默认把窗口弄成透底。
    if (qEnvironmentVariableIsSet("FLUXHUB_TRANSPARENT")) {
        page->setBackgroundColor(Qt::transparent);
        view.setAttribute(Qt::WA_TranslucentBackground, true);
    }

    const QString js = webChannelJs();
    if (!js.isEmpty()) {
        QWebEngineScript script;
        script.setName(QStringLiteral("qwebchannel"));
        script.setSourceCode(js);
        script.setInjectionPoint(QWebEngineScript::DocumentCreation);
        script.setWorldId(QWebEngineScript::MainWorld);
        script.setRunsOnSubFrames(false);
        page->scripts().insert(script);
    }

    auto *bridge = new HostBridge(&view);
    auto *channel = new QWebChannel(page);
    // 对象名必须与 qwebchannel.ts 里的 channel.objects.hostBridge 一致。
    channel->registerObject(QStringLiteral("hostBridge"), bridge);
    page->setWebChannel(channel);

    // 打开持久库要在页面加载之前：否则首屏那几个命令会跑在临时库上，
    // 界面显示「已保存」而进程一退就没了（L1 之前正是这个表现）。
    // 失败不阻断：storageInit 已把原因写进日志，界面照常可用。
    bridge->storageInit();
    // 干净退出：WAL checkpoint + 删 -wal/-shm，日志能看出「上次是正常关闭的」。
    QObject::connect(&app, &QCoreApplication::aboutToQuit, bridge, &HostBridge::storageShutdown);

    view.load(QUrl::fromLocalFile(QFileInfo(bundle).absoluteFilePath()));
    view.show();

    std::fprintf(stderr, "[fluxhub] qt6 shell up, bundle=%s\n", qPrintable(bundle));
    return app.exec();
}
