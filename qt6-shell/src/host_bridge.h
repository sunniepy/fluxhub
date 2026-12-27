// Qt6 壳的 HostBridge：QWebChannel 对象名必须与前端一致（hostBridge）。
//
// 前端 src/lib/bridge/qwebchannel.ts 约定：
//   ready(cb) / setHitRegions(regions, cb) / sendCommand(name, args, cb)
//   nativeMenu(kind, cb) / setSubtitle(index, cb)
//   信号 holeRect / nativeEvent
// slot 名字或签名一改，前端就会拿到 undefined 并静默不工作，所以这里逐个对齐。
#pragma once

#include <QJsonObject>
#include <QJSValue>
#include <QObject>
#include <QString>
#include <QVariantMap>

class HostBridge : public QObject {
    Q_OBJECT

public:
    explicit HostBridge(QObject *parent = nullptr);

    // 生命周期：打开/关闭持久库（<data_dir>/fluxhub.db）。必须在任何命令之前调 init，
    // 否则命令跑在临时库上、写的东西活不过进程。
    // 返回 "persistent"（真落盘）或 "ephemeral"（本次不保存）；原因已写进日志。
    QString storageInit();
    // 幂等。让 SQLite 把 WAL 收尾（checkpoint + 删 -wal/-shm），便于判断「有没有干净退出」。
    void storageShutdown();

public slots:
    // 宿主版本与平台标识。平台串必须与 Rust host_api 的 linux-qt 一致。
    void ready(const QJSValue &callback);

    // 命中区域上报：Qt6 壳没有实现 ShapeInput/输入形状，host_api 回 applied=false
    // 与 input_capture="webview"，前端可据此如实提示。
    void setHitRegions(const QJSValue &regions, const QJSValue &callback);

    // 通用命令入口：语义全部委托给 Rust 的 host_api（C ABI）。
    void sendCommand(const QString &name, const QJSValue &args, const QJSValue &callback);

    // 原生菜单：Qt6 壳没有内置播放器/原生菜单，走 C ABI 由 host_api 如实回未实现。
    void nativeMenu(const QString &kind, const QJSValue &callback);

    // 字幕切换：同样走 C ABI；Qt6 无播放器时 host_api 明确拒绝，不伪造成功。
    void setSubtitle(int index, const QJSValue &callback);

signals:
    // 洞矩形变化（逻辑坐标，前端自己乘 scale）。
    void holeRect(const QVariantMap &rect);
    // 原生事件（播放状态、首帧、错误）。
    void nativeEvent(const QVariantMap &event);

private:
    // 调 C ABI 并解析回 {ok, result, error}。
    QJsonObject dispatch(const QString &name, const QJsonObject &args) const;
};
