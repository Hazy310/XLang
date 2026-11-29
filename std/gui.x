// gui.x —— 基于 dl_* 的 Win32 GUI 对话框库（W 系列，中文安全）
// 用法：import std.gui;  std.gui.info("内容","标题");

// 内部：调 user32!MessageBoxW(hwnd, text, title, flags) -> 按钮 ID
// MB 常量(十进制)：OK=0 OKCANCEL=1 YESNO=4 ICONERROR=16 ICONQUESTION=32 ICONWARNING=48 ICONINFORMATION=64
fn _mb(text, title, flags) {
    let u = dl_open("user32.dll");
    let f = dl_sym(u, "MessageBoxW");
    let r = dl_call(f, [0, dl_wstr(text), dl_wstr(title), flags]);
    r
}

// 纯提示（只有一个 OK 按钮）
fn msg(text, title) {
    std.gui._mb(text, title, 0)
}
// 信息（i 图标）
fn info(text, title) {
    std.gui._mb(text, title, 64)
}
// 警告（! 图标）
fn warn(text, title) {
    std.gui._mb(text, title, 48)
}
// 错误（x 图标）
fn error(text, title) {
    std.gui._mb(text, title, 16)
}
// 确认（是/否 + 问号图标），返回 true=是 false=否
fn confirm(text, title) {
    std.gui._mb(text, title, 36) == 6
}
// 确定/取消，返回 true=确定 false=取消
fn ask(text, title) {
    std.gui._mb(text, title, 1) == 1
}
