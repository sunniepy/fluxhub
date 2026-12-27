#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef void GObject;
typedef void GtkWidget;
typedef int gboolean;
typedef unsigned long gulong;

static void *gtk_lib, *webkit_lib, *glib_lib, *gobject_lib;
static gboolean (*fn_gtk_init_check)(int *, char ***);
static GtkWidget *(*fn_gtk_window_new)(int);
static void (*fn_gtk_window_set_title)(GtkWidget *, const char *);
static void (*fn_gtk_window_set_default_size)(GtkWidget *, int, int);
static void (*fn_gtk_container_add)(GObject *, GtkWidget *);
static void (*fn_gtk_widget_show_all)(GtkWidget *);
static void (*fn_gtk_widget_realize)(GtkWidget *);
static void (*fn_gtk_widget_override_background_color)(GtkWidget *, int, const void *);
static void (*fn_gtk_main)(void);
static void (*fn_gtk_main_quit)(void);
static gulong (*fn_g_signal_connect_data)(GObject *, const char *, void *, void *, void *, int);
static unsigned int (*fn_g_timeout_add)(unsigned int, void *, void *);
static GObject *(*fn_manager_new)(void);
static gboolean (*fn_register_handler)(GObject *, const char *);
static GtkWidget *(*fn_view_new)(GObject *);
static void (*fn_view_set_background_color)(GtkWidget *, const void *);
static void (*fn_load_html)(GtkWidget *, const char *, const char *);
static void (*fn_load_uri)(GtkWidget *, const char *);
static void (*fn_run_javascript)(GtkWidget *, const char *, void *, void *, void *);
static void *(*fn_result_value)(void *);
static char *(*fn_value_to_string)(void *);
static void (*fn_g_free)(void *);

/* 播放窗口需要的窗口/几何/全屏能力（本机只有 GTK 运行库，全部走 dlsym）。 */
static void *gdk_lib;
static void *(*fn_gtk_widget_get_window)(GtkWidget *);
static unsigned long (*fn_gdk_x11_window_get_xid)(void *);
static int (*fn_gtk_widget_get_allocated_width)(GtkWidget *);
static int (*fn_gtk_widget_get_allocated_height)(GtkWidget *);
static void (*fn_gtk_window_fullscreen)(GtkWidget *);
static void (*fn_gtk_window_unfullscreen)(GtkWidget *);
static void (*fn_gtk_widget_destroy)(GtkWidget *);
static int (*fn_gtk_widget_get_scale_factor)(GtkWidget *);

/* 输入形状（点击穿透）：GTK 3 / X11 的 SHAPE Input 只影响命中测试，不裁绘制。
 * 与 Windows 的窗口 region 不同，这里能保留可见内容只让鼠标穿过去。 */
typedef struct { int x, y, width, height; } FhCairoRect;
static void *cairo_lib;
static void *(*fn_cairo_region_create)(void);
static void *(*fn_cairo_region_union_rectangle)(void *, const FhCairoRect *);
static void (*fn_cairo_region_destroy)(void *);
static void (*fn_gdk_window_input_shape_combine_region)(void *, void *, int, int);

static void (*message_callback)(void *, void *);
static GObject *active_manager;

/*
 * 每个窗口一个 manager，各自订阅自己的脚本消息通道。
 * `fh_set_callback` 的单一全局回调无法区分「消息来自主窗口还是播放窗口」，
 * 而播放窗口的命令必须走另一套处理（play/pause/seek…），所以这里按 manager
 * 建一张小表把回调分流。窗口只有主窗 + 播放窗，4 个槽足够。
 */
#define FH_MAX_SUBS 4
static struct {
    GObject *manager;
    void (*callback)(void *, void *);
} subs[FH_MAX_SUBS];
static int sub_count;

static void *open_lib(const char *name) {
    return dlopen(name, RTLD_NOW | RTLD_GLOBAL);
}

#define LOAD(handle, var, symbol) do { \
    var = dlsym((handle), (symbol)); \
    if (!(var)) { fprintf(stderr, "[fluxhub] missing %s\n", (symbol)); return -1; } \
} while (0)

static void on_destroy(GtkWidget *window, void *data) {
    (void)window;
    (void)data;
    fn_gtk_main_quit();
}

static int on_message(GObject *manager, void *result, void *data) {
    (void)data;
    int i;
    for (i = 0; i < sub_count; i++) {
        if (subs[i].manager == manager) {
            if (subs[i].callback) subs[i].callback(manager, result);
            return 0;
        }
    }
    /* 主窗口走全局回调（`fh_set_callback`）：把 manager 一并交给 Rust，
     * 上层才能识别这条消息属于哪个窗口，而不是靠「只有一个窗口」的假设。 */
    if (message_callback && result) message_callback(manager, result);
    return 0;
}

int fh_load(void) {
    gtk_lib = open_lib("libgtk-3.so.0");
    gobject_lib = open_lib("libgobject-2.0.so.0");
    glib_lib = open_lib("libglib-2.0.so.0");
    webkit_lib = open_lib("libwebkit2gtk-4.1.so.0");
    if (!webkit_lib) webkit_lib = open_lib("libwebkit2gtk-4.0.so.37");
    if (!webkit_lib) webkit_lib = open_lib("libwebkit2gtk-4.0.so.18");
    if (!gtk_lib || !gobject_lib || !glib_lib || !webkit_lib) return -1;

    LOAD(gtk_lib, fn_gtk_init_check, "gtk_init_check");
    LOAD(gtk_lib, fn_gtk_window_new, "gtk_window_new");
    LOAD(gtk_lib, fn_gtk_window_set_title, "gtk_window_set_title");
    LOAD(gtk_lib, fn_gtk_window_set_default_size, "gtk_window_set_default_size");
    LOAD(gtk_lib, fn_gtk_container_add, "gtk_container_add");
    LOAD(gtk_lib, fn_gtk_widget_show_all, "gtk_widget_show_all");
    LOAD(gtk_lib, fn_gtk_widget_realize, "gtk_widget_realize");
    LOAD(gtk_lib, fn_gtk_widget_override_background_color, "gtk_widget_override_background_color");
    LOAD(gtk_lib, fn_gtk_main, "gtk_main");
    LOAD(gtk_lib, fn_gtk_main_quit, "gtk_main_quit");
    LOAD(gobject_lib, fn_g_signal_connect_data, "g_signal_connect_data");
    LOAD(glib_lib, fn_g_timeout_add, "g_timeout_add");
    LOAD(webkit_lib, fn_manager_new, "webkit_user_content_manager_new");
    LOAD(webkit_lib, fn_register_handler, "webkit_user_content_manager_register_script_message_handler");
    LOAD(webkit_lib, fn_view_new, "webkit_web_view_new_with_user_content_manager");
    LOAD(webkit_lib, fn_view_set_background_color, "webkit_web_view_set_background_color");
    LOAD(webkit_lib, fn_load_html, "webkit_web_view_load_html");
    LOAD(webkit_lib, fn_load_uri, "webkit_web_view_load_uri");
    LOAD(webkit_lib, fn_run_javascript, "webkit_web_view_run_javascript");
    LOAD(webkit_lib, fn_result_value, "webkit_javascript_result_get_js_value");
    LOAD(webkit_lib, fn_value_to_string, "jsc_value_to_string");
    LOAD(glib_lib, fn_g_free, "g_free");

    /*
     * 播放窗口：拿宿主 XID 供 mpv 附着、拿窗口尺寸做几何同步、切全屏、销毁。
     * GDK 的 X11 后端单独一个 so，`gdk_x11_window_get_xid` 不在 libgtk 里，
     * 但也可能在 libgtk 的依赖作用域内——两边都试一次。
     */
    gdk_lib = open_lib("libgdk-3.so.0");
    LOAD(gtk_lib, fn_gtk_widget_get_window, "gtk_widget_get_window");
    LOAD(gtk_lib, fn_gtk_widget_get_allocated_width, "gtk_widget_get_allocated_width");
    LOAD(gtk_lib, fn_gtk_widget_get_allocated_height, "gtk_widget_get_allocated_height");
    LOAD(gtk_lib, fn_gtk_window_fullscreen, "gtk_window_fullscreen");
    LOAD(gtk_lib, fn_gtk_window_unfullscreen, "gtk_window_unfullscreen");
    LOAD(gtk_lib, fn_gtk_widget_destroy, "gtk_widget_destroy");
    LOAD(gtk_lib, fn_gtk_widget_get_scale_factor, "gtk_widget_get_scale_factor");
    fn_gdk_x11_window_get_xid = NULL;
    if (gdk_lib) fn_gdk_x11_window_get_xid = dlsym(gdk_lib, "gdk_x11_window_get_xid");
    if (!fn_gdk_x11_window_get_xid) fn_gdk_x11_window_get_xid = dlsym(gtk_lib, "gdk_x11_window_get_xid");
    if (!fn_gdk_x11_window_get_xid) {
        fprintf(stderr, "[fluxhub] missing gdk_x11_window_get_xid\n");
        return -1;
    }
    /* 输入形状是可选的点击穿透能力：符号缺失时返回 0，上层如实报 applied:false。 */
    cairo_lib = open_lib("libcairo.so.2");
    if (cairo_lib) {
        fn_cairo_region_create = dlsym(cairo_lib, "cairo_region_create");
        fn_cairo_region_union_rectangle = dlsym(cairo_lib, "cairo_region_union_rectangle");
        fn_cairo_region_destroy = dlsym(cairo_lib, "cairo_region_destroy");
    }
    fn_gdk_window_input_shape_combine_region = NULL;
    if (gdk_lib) fn_gdk_window_input_shape_combine_region = dlsym(gdk_lib, "gdk_window_input_shape_combine_region");
    if (!fn_gdk_window_input_shape_combine_region) fn_gdk_window_input_shape_combine_region = dlsym(gtk_lib, "gdk_window_input_shape_combine_region");
    return 0;
}

/*
 * 后端选择：WebKitGTK 在 Wayland 下依赖 EGL 合成，本机没有 /dev/dri 时
 * `gtk_init_check` 仍会选中 Wayland 并成功返回，但窗口建不出来（实测 X11
 * 窗口数为 0，日志只有 "Nested Wayland compositor could not initialize EGL"）。
 * 因此这里在用户未显式指定 GDK_BACKEND 时优先 X11（XWayland），失败再退 Wayland。
 *
 * 桌面启动器在 Wayland 会话里常常只导出 WAYLAND_DISPLAY 而不给 DISPLAY，
 * 但 XWayland 仍在 :0 上可用——所以没有 DISPLAY 时也要探测 X11，而不是直接放弃。
 * 用户显式设置 GDK_BACKEND 时尊重其选择，不覆盖。
 */
int fh_init(void) {
    const char *forced = getenv("GDK_BACKEND");
    if (forced && *forced) {
        /*
         * 显式 GDK_BACKEND 也要有可用的显示目标。桌面启动器可能继承到
         * GDK_BACKEND=x11 却没导出 DISPLAY（XWayland 场景常见），此时
         * gtk_init_check 会失败。补上 XWayland 默认的 :0，再交给 GTK。
         */
        if (!getenv("DISPLAY") && !getenv("WAYLAND_DISPLAY")) setenv("DISPLAY", ":0", 1);
        return fn_gtk_init_check(NULL, NULL);
    }

    const char *saved_display = getenv("DISPLAY");
    char *display_copy = saved_display ? strdup(saved_display) : NULL;
    int had_display = saved_display && *saved_display;

    /* 探测 X11：有 DISPLAY 用原值，没有则试 XWayland 常见的 :0。 */
    if (had_display) {
        setenv("GDK_BACKEND", "x11", 1);
        if (fn_gtk_init_check(NULL, NULL)) { free(display_copy); return 1; }
        unsetenv("GDK_BACKEND");
    } else {
        setenv("DISPLAY", ":0", 1);
        setenv("GDK_BACKEND", "x11", 1);
        if (fn_gtk_init_check(NULL, NULL)) {
            /* 探测成功：保留 DISPLAY=:0，后续建窗依赖它。 */
            free(display_copy);
            return 1;
        }
        unsetenv("GDK_BACKEND");
        unsetenv("DISPLAY");
    }

    /* X11 不可用：退回 Wayland（无 /dev/dri 时窗口可能仍建不出来，但如实交由上层处理）。 */
    const char *wayland = getenv("WAYLAND_DISPLAY");
    if (wayland && *wayland) {
        setenv("GDK_BACKEND", "wayland", 1);
        int ok = fn_gtk_init_check(NULL, NULL);
        unsetenv("GDK_BACKEND");
        if (ok) { free(display_copy); return 1; }
    }

    /* 两者都失败：恢复原 DISPLAY，让上层按"需要可用 DISPLAY/WAYLAND_DISPLAY"报错。 */
    if (display_copy) {
        setenv("DISPLAY", display_copy, 1);
        free(display_copy);
    }
    return fn_gtk_init_check(NULL, NULL);
}
void *fh_window_new(void) {
    GtkWidget *window = fn_gtk_window_new(0);
    if (window) fn_g_signal_connect_data(window, "destroy", (void *)on_destroy, NULL, NULL, 0);
    return window;
}
void fh_window_title(void *window, const char *title) { fn_gtk_window_set_title(window, title); }
void fh_window_size(void *window, int width, int height) { fn_gtk_window_set_default_size(window, width, height); }
void *fh_manager_new(void) { return fn_manager_new(); }
int fh_register_handler(void *manager, const char *name) {
    active_manager = manager;
    return fn_register_handler(manager, name);
}
void fh_set_callback(void (*callback)(void *, void *)) {
    message_callback = callback;
    fn_g_signal_connect_data(active_manager, "script-message-received::fluxhub", (void *)on_message, NULL, NULL, 0);
}

void *fh_view_new(void *manager) { return fn_view_new(manager); }
void fh_container_add(void *window, void *view) { fn_gtk_container_add(window, view); }
void fh_show_all(void *window) { fn_gtk_widget_show_all(window); }
void fh_load_html(void *view, const char *html) { fn_load_html(view, html, "file:///"); }
void fh_run_javascript(void *view, const char *script) { fn_run_javascript(view, script, NULL, NULL, NULL); }
char *fh_result_string(void *result) {
    void *value = fn_result_value(result);
    return value ? fn_value_to_string(value) : NULL;
}
void fh_free(void *pointer) { fn_g_free(pointer); }
void fh_main(void) { fn_gtk_main(); }

void fh_widget_realize(void *window) { fn_gtk_widget_realize(window); }

/* ---- 播放窗口：宿主原生句柄 / 几何 / 全屏 / 销毁 ---- */

/*
 * 宿主窗口的 XID。mpv 用 `--wid` 把画面画进**这个窗口的子窗口**，
 * 所以它必须是一个已 realize 的真实 X 窗口；拿不到就返回 0，
 * 上层据此拒绝启动播放，而不是画到一个不存在的窗口上。
 */
unsigned long fh_widget_xid(void *widget) {
    if (!widget) return 0;
    void *gdk_window = fn_gtk_widget_get_window((GtkWidget *)widget);
    if (!gdk_window) return 0;
    return fn_gdk_x11_window_get_xid(gdk_window);
}

/* 当前分配尺寸（逻辑 px）。窗口还没实化时返回 0×0，上层按 0 处理。 */
void fh_widget_alloc(void *widget, int *width, int *height) {
    if (!widget) { if (width) *width = 0; if (height) *height = 0; return; }
    if (width) *width = fn_gtk_widget_get_allocated_width((GtkWidget *)widget);
    if (height) *height = fn_gtk_widget_get_allocated_height((GtkWidget *)widget);
}

void fh_window_fullscreen(void *window, int on) {
    if (!window) return;
    if (on) fn_gtk_window_fullscreen((GtkWidget *)window);
    else fn_gtk_window_unfullscreen((GtkWidget *)window);
}

void fh_widget_destroy(void *widget) { if (widget) fn_gtk_widget_destroy((GtkWidget *)widget); }

/* 逻辑像素 → 设备像素的倍率。视频子窗口的坐标是 X 设备像素，而页面给的是
 * CSS 像素；两者之间只差这一个因子。拿不到就按 1 处理（X11 桌面常见值）。 */
int fh_scale_factor(void *widget) {
    if (!widget) return 1;
    int f = fn_gtk_widget_get_scale_factor((GtkWidget *)widget);
    return f > 0 ? f : 1;
}

/* 在 GTK 主循环上挂一个周期回调：内置播放器的状态泵用它把快照推给页面。
 * `g_timeout_add` 的 GSourceFunc 是 `gboolean (*)(gpointer)`，这里直接把 Rust
 * 的 extern "C" fn 当函数指针传入，data 原样带回。返回 1 继续、0 移除。 */
unsigned int fh_timeout_add(unsigned int ms, int (*cb)(void *), void *data) {
    if (!cb) return 0;
    return fn_g_timeout_add(ms, (void *)cb, data);
}

/* 把设备像素捕获矩形写进 GtkWidget 的 GdkWindow 输入形状：
 *   count < 0 → 传 NULL 重置为默认输入形状；
 *   count == 0 → 空 region（整窗点击穿透，不裁可见内容）；
 *   count > 0 → 逐矩形 union。
 * 返回 0 表示运行库缺符号/窗口未 realize，由上层如实报未应用。 */
int fh_window_input_shape(void *widget, const int *rects, int count) {
    if (!widget || !fn_gtk_widget_get_window || !fn_gdk_window_input_shape_combine_region) return 0;
    void *gdk_window = fn_gtk_widget_get_window((GtkWidget *)widget);
    if (!gdk_window) return 0;
    if (count < 0) {
        fn_gdk_window_input_shape_combine_region(gdk_window, NULL, 0, 0);
        return 1;
    }
    if (count > 0 && !rects) return 0;
    if (!fn_cairo_region_create || !fn_cairo_region_union_rectangle || !fn_cairo_region_destroy) return 0;
    void *region = fn_cairo_region_create();
    if (!region) return 0;
    for (int i = 0; i < count; i++) {
        FhCairoRect r = { rects[i * 4], rects[i * 4 + 1], rects[i * 4 + 2], rects[i * 4 + 3] };
        fn_cairo_region_union_rectangle(region, &r);
    }
    fn_gdk_window_input_shape_combine_region(gdk_window, region, 0, 0);
    fn_cairo_region_destroy(region);
    return 1;
}

void fh_load_uri(void *view, const char *uri) { fn_load_uri((GtkWidget *)view, uri); }

/* 给指定 manager 注册一个消息通道，并把它的回调记进分发表。
 * 与 `fh_register_handler` + `fh_set_callback` 的区别：不碰全局 `active_manager`，
 * 因此可以给第二个窗口单开一条通道，两个窗口的消息不会互相串。 */
int fh_subscribe(void *manager, const char *name, void (*callback)(void *, void *)) {
    if (!manager || sub_count >= FH_MAX_SUBS) return 0;
    char signal[128];
    snprintf(signal, sizeof(signal), "script-message-received::%s", name);
    if (!fn_register_handler((GObject *)manager, name)) return 0;
    subs[sub_count].manager = (GObject *)manager;
    subs[sub_count].callback = callback;
    sub_count++;
    fn_g_signal_connect_data((GObject *)manager, signal, (void *)on_message, NULL, NULL, 0);
    return 1;
}

/*
 * 把 WebView / 窗口容器的**原生底色**刷成深色。启动屏 HTML 铺满前的那几帧里，
 * 窗口会露出自身默认底色；不设就是纯白，用户看到「空白窗」。
 * GdkRGBA 是 4 个 double（本机无 gdk 头文件，按公开 ABI 自行布局）。
 * 颜色 #0F141C 与启动屏 / 正文底色一致。
 */
typedef struct { double r, g, b, a; } FhRgba;

/* GTK_STATE_FLAG_NORMAL = 0 */
#define FH_GTK_STATE_NORMAL 0

void fh_set_view_background(void *view) {
    FhRgba color = { 15.0 / 255.0, 20.0 / 255.0, 28.0 / 255.0, 1.0 };
    fn_view_set_background_color(view, (const void *)&color);
}

void fh_set_window_background(void *window) {
    FhRgba color = { 15.0 / 255.0, 20.0 / 255.0, 28.0 / 255.0, 1.0 };
    fn_gtk_widget_override_background_color(window, FH_GTK_STATE_NORMAL, (const void *)&color);
}

/*
 * 两段加载：先画启动屏，再换真页面。
 *
 * 为什么：真页面是 228KB HTML + 175KB bundle，WebKit 要等脚本执行完才首绘
 * （真机 dom-ready 热 1.8–2.1s / 冷 3.5s / 换新二进制后首跑 5.2s）。这段
 * 时间里窗口即使已 map，内容缓冲是空的——合成器把空缓冲当透明窗画，用户能
 * 看到桌面和背后窗口的文字透过窗口，随后突然变成完整界面。既像「没打开」，
 * 也像「花屏」。
 *
 * 做法：先 load 一张 ~1KB 的启动屏（纯内联 CSS，一帧即可绘制），等它 FINISHED
 * 后再留 120ms 让它真正落一帧，然后换成真页面；真页面 FINISHED 时才回调
 * （dom-ready 打点 / 崩溃提示）。用户看到的顺序变成「品牌启动屏 → 界面」。
 */
static char *staged_html;
static void (*staged_cb)(void *);
static int staged_stage; /* 0=启动屏加载中，1=启动屏完成，2=主页面加载中 */

static gboolean staged_load_app(void *view) {
    staged_stage = 2;
    if (staged_html) fn_load_html((GtkWidget *)view, staged_html, "file:///");
    return 0; /* G_SOURCE_REMOVE */
}

static gboolean staged_timeout(void *user) {
    if (staged_cb) staged_cb(user);
    return 0;
}

static void on_load_changed_staged(GtkWidget *view, int event, void *user) {
    if (event != 3) return; /* WEBKIT_LOAD_FINISHED */
    if (staged_stage == 0) {
        staged_stage = 1;
        fn_g_timeout_add(120, (void *)staged_load_app, view);
    } else if (staged_stage == 2) {
        if (staged_cb) staged_cb(user);
    }
}

void fh_show_staged(void *view, void *window, const char *splash, const char *app, void (*cb)(void *)) {
    staged_cb = cb;
    staged_stage = 0;
    free(staged_html);
    staged_html = app ? strdup(app) : NULL;
    fn_g_signal_connect_data(view, "load-changed", (void *)on_load_changed_staged, window, NULL, 0);
    fn_load_html(view, splash, "file:///");
    fn_gtk_widget_show_all(window);
    /* 兜底：主页面若在 8s 内没到（极端慢机器），仍要让窗口状态/崩溃提示收尾。
       窗口此时已经有启动屏，不会出现「永不显示」。 */
    fn_g_timeout_add(8000, (void *)staged_timeout, window);
}
