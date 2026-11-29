// core.x —— 窗口与子控件基础（创建/显示/事件/销毁/布局）
// 常量：WS_CHILD|WS_VISIBLE = 1342177280；SW_SHOW=5 SW_HIDE=0

// 创建主窗口（Rust 内置，自带 WndProc + 事件队列），返回句柄
fn window(title, w, h) {
    win_create(title, w, h)
}

// 显示窗口
fn show(hwnd) {
    dl_call(std.xgui.api_sym("ShowWindow"), [hwnd, 5])
}

// 隐藏窗口
fn hide(hwnd) {
    dl_call(std.xgui.api_sym("ShowWindow"), [hwnd, 0])
}

// 取下一个事件 dict {type:"close"/"click", ctrl:id}（阻塞轮询）
fn next(hwnd) {
    win_next(hwnd)
}

// 非阻塞取事件：无事件返回 {type:"none"}；游戏循环/物理推进用
fn poll(hwnd) {
    win_poll(hwnd)
}

// 关闭并销毁窗口（同步 DestroyWindow）
// 警告：事件循环运行期间不要在处理器里调用它——销毁后 win_next 对死句柄永久阻塞，
// 程序卡死、被强杀时连带宿主控制台一起关闭（闪退）。循环中请改用 quit()
fn close(hwnd) {
    dl_call(std.xgui.api_sym("DestroyWindow"), [hwnd])
}

// 异步关窗（PostMessageW WM_CLOSE）：向窗口投递关闭消息，事件泵会收到 close 事件后
// 正常收尾，是事件循环内关窗（退出按钮/退出菜单）的唯一安全方式
fn quit(hwnd) {
    dl_call(std.xgui.api_sym("PostMessageW"), [hwnd, 16, 0, 0])
}

// 内部：创建子控件（系统预定义类，无需回调），id 为控件编号（事件里对应 ev["ctrl"]）
fn ctrl_w(parent, cls, text, x, y, w, h, id) {
    dl_call(std.xgui.api_sym("CreateWindowExW"),
        [0, dl_wstr(cls), dl_wstr(text), 1342177280, x, y, w, h, parent, id, 0, 0])
}

// 内部：带样式叠加创建子控件（style 与 WS_CHILD|WS_VISIBLE 按位合并）
fn ctrl_w_st(parent, cls, text, x, y, w, h, id, style) {
    dl_call(std.xgui.api_sym("CreateWindowExW"),
        [0, dl_wstr(cls), dl_wstr(text), 1342177280 + style, x, y, w, h, parent, id, 0, 0])
}

// 移动/缩放控件或窗口（MoveWindow，repaint=1）
fn move_ctrl(ctrl, x, y, w, h) {
    dl_call(std.xgui.api_sym("MoveWindow"), [ctrl, x, y, w, h, 1])
}

// 聚焦控件
fn focus(ctrl) {
    dl_call(std.xgui.api_sym("SetFocus"), [ctrl])
}

// 启用/禁用控件（on=1 启用 / 0 禁用）
fn enable(ctrl, on) {
    dl_call(std.xgui.api_sym("EnableWindow"), [ctrl, on])
}
