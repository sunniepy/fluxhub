#include "host_bridge.h"

#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonValue>
#include <QDebug>
#include <QLoggingCategory>
#include <QMetaObject>

extern "C" {
// Rust 侧 shell::capi。返回 malloc 的 JSON 文本，必须用 fh_host_free 释放。
char *fh_host_dispatch(const char *shell, const char *name, const char *args_json);
// 生命周期符号：与 WebKit 壳 run() 里、Tauri setup 里做的 storage_init 是同一件事。
// init 返回 {ok, shell, storage, path?, problem?}；ok 只表示「调用成功」，
// 是否真落盘要看 storage == "persistent"。
char *fh_host_init(const char *shell);
char *fh_host_shutdown(void);
void fh_host_free(char *s);
}

namespace {
constexpr const char *kShellId = "linux-qt";

// 调用方传进来的 JS 回调可能不是函数（例如前端 bug），统一在这里挡掉。
bool callable(const QJSValue &cb)
{
    return cb.isCallable();
}
} // namespace

HostBridge::HostBridge(QObject *parent)
    : QObject(parent)
{
}

namespace {

// C ABI 的回包统一是 {ok, result, error} 的 JSON 文本，且内存归 Rust 分配，
// 必须立刻 fh_host_free。解不出来就返回一个带 error 的空对象，绝不返回半份。
QJsonObject takeReply(char *raw)
{
    if (!raw) {
        return QJsonObject{{QStringLiteral("ok"), false},
                           {QStringLiteral("error"), QStringLiteral("host reply returned null")}};
    }
    const QByteArray text(raw);
    fh_host_free(raw);
    QJsonParseError err{};
    const QJsonDocument doc = QJsonDocument::fromJson(text, &err);
    if (err.error != QJsonParseError::NoError || !doc.isObject()) {
        return QJsonObject{{QStringLiteral("ok"), false},
                           {QStringLiteral("error"), QStringLiteral("bad json from host: %1").arg(err.errorString())}};
    }
    return doc.object();
}

// JS 槽位直接 resolve `{ok,...}`：把 C ABI 的 {ok, result, error} 信封摊平成
// 结果对象（保留 accepted/applied/input_capture 等字段），失败则带 error。
QJsonObject slotResult(const QJsonObject &reply)
{
    if (reply.value(QStringLiteral("ok")).toBool()) {
        const QJsonValue result = reply.value(QStringLiteral("result"));
        QJsonObject out = result.isObject() ? result.toObject() : QJsonObject{};
        if (!out.contains(QStringLiteral("ok"))) out.insert(QStringLiteral("ok"), true);
        return out;
    }
    return QJsonObject{
        {QStringLiteral("ok"), false},
        {QStringLiteral("error"), reply.value(QStringLiteral("error")).toString(QStringLiteral("unsupported"))},
    };
}

} // namespace

QString HostBridge::storageInit()
{
    const QByteArray shellUtf8(kShellId);
    const QJsonObject reply = takeReply(fh_host_init(shellUtf8.constData()));
    if (!reply.value(QStringLiteral("ok")).toBool()) {
        qWarning() << "[fluxhub] storage init failed:" << reply.value(QStringLiteral("error")).toString();
        return QStringLiteral("ephemeral");
    }
    const QJsonObject result = reply.value(QStringLiteral("result")).toObject();
    const QString storage = result.value(QStringLiteral("storage")).toString();
    if (storage != QStringLiteral("persistent")) {
        // 不阻断启动：界面照常可用，只是本次写入不落盘。原因必须说出来。
        qWarning() << "[fluxhub] storage not persistent:" << result.value(QStringLiteral("problem")).toString();
        return QStringLiteral("ephemeral");
    }
    qInfo() << "[fluxhub] storage persistent at" << result.value(QStringLiteral("path")).toString();
    return storage;
}

void HostBridge::storageShutdown()
{
    const QJsonObject reply = takeReply(fh_host_shutdown());
    if (!reply.value(QStringLiteral("ok")).toBool()) {
        qWarning() << "[fluxhub] storage shutdown failed:" << reply.value(QStringLiteral("error")).toString();
    }
}

QJsonObject HostBridge::dispatch(const QString &name, const QJsonObject &args) const
{
    const QByteArray nameUtf8 = name.toUtf8();
    const QByteArray argsUtf8 = QJsonDocument(args).toJson(QJsonDocument::Compact);

    char *raw = fh_host_dispatch(kShellId, nameUtf8.constData(), argsUtf8.constData());
    if (!raw) {
        // C ABI 明确承诺不返回空指针；走到这里说明链接到了别的库。
        return QJsonObject{{QStringLiteral("ok"), false},
                           {QStringLiteral("error"), QStringLiteral("host dispatch returned null")}};
    }
    const QByteArray text(raw);
    fh_host_free(raw);

    QJsonParseError err{};
    const QJsonDocument doc = QJsonDocument::fromJson(text, &err);
    if (err.error != QJsonParseError::NoError || !doc.isObject()) {
        return QJsonObject{{QStringLiteral("ok"), false},
                           {QStringLiteral("error"), QStringLiteral("bad json from host: %1").arg(err.errorString())}};
    }
    return doc.object();
}

void HostBridge::ready(const QJSValue &callback)
{
    const QJsonObject reply = dispatch(QStringLiteral("host_info"), QJsonObject{});
    const QJsonObject info = reply.value(QStringLiteral("result")).toObject();
    if (callable(callback)) {
        callback.call({QJSValue(info.value(QStringLiteral("version")).toString())});
    }
}

void HostBridge::setHitRegions(const QJSValue &regions, const QJSValue &callback)
{
    // 前端传的是 JS 数组，转成 JSON 需要经过 QVariant 再序列化。
    const QJsonValue asJson = QJsonValue::fromVariant(regions.toVariant());
    const QJsonObject args{{QStringLiteral("regions"), asJson.isArray() ? asJson : QJsonValue(QJsonArray{})}};
    const QJsonObject reply = dispatch(QStringLiteral("set_hit_regions"), args);
    const QJsonObject out = slotResult(reply);
    if (callable(callback)) {
        callback.call({QJSValue(out.toVariantMap())});
    }
}

void HostBridge::sendCommand(const QString &name, const QJSValue &args, const QJSValue &callback)
{
    const QJsonValue argsJson = QJsonValue::fromVariant(args.toVariant());
    const QJsonObject reply =
        dispatch(name, argsJson.isObject() ? argsJson.toObject() : QJsonObject{});

    const bool ok = reply.value(QStringLiteral("ok")).toBool();
    // 成功回 result，失败回 {error}：前端 resolve 的是一等值，不能塞整个信封。
    QJSValue out;
    if (ok) {
        out = QJSValue(reply.value(QStringLiteral("result")).toVariant());
    } else {
        out = QJSValue(QVariantMap{{QStringLiteral("error"),
                                    reply.value(QStringLiteral("error")).toString()}});
    }
    if (callable(callback)) {
        callback.call({out});
    }
}

void HostBridge::nativeMenu(const QString &kind, const QJSValue &callback)
{
    // Qt6 壳没有内置播放器；仍走统一 C ABI，由 host_api 如实回「该壳未实现」，
    // 不在 C++ 里硬编码另一套文案或假成功。
    const QJsonObject reply =
        dispatch(QStringLiteral("native_menu"), QJsonObject{{QStringLiteral("kind"), kind}});
    const QJsonObject out = slotResult(reply);
    if (!out.value(QStringLiteral("ok")).toBool()) {
        qInfo() << "[fluxhub] nativeMenu unavailable:" << out.value(QStringLiteral("error")).toString();
    }
    if (callable(callback)) {
        callback.call({QJSValue(out.toVariantMap())});
    }
}

void HostBridge::setSubtitle(int index, const QJSValue &callback)
{
    const QJsonObject reply =
        dispatch(QStringLiteral("set_subtitle"), QJsonObject{{QStringLiteral("index"), index}});
    const QJsonObject out = slotResult(reply);
    if (callable(callback)) {
        callback.call({QJSValue(out.toVariantMap())});
    }
}
