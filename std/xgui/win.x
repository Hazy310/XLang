// win.x —— 窗口状态与外观（标题/位置/窗态/置顶/图标/背景/屏幕）

// 窗口标题（复用文本模块）
fn set_title(win, str) {
    std.xgui.set_text(win, str)
}

// 窗口移动/缩放
fn resize(win, x, y, w, h) {
    std.xgui.move_ctrl(win, x, y, w, h)
}

// 最大化（SW_MAXIMIZE=3）
fn maximize(win) {
    dl_call(std.xgui.api_sym("ShowWindow"), [win, 3])
}

// 最小化（SW_MINIMIZE=6）
fn minimize(win) {
    dl_call(std.xgui.api_sym("ShowWindow"), [win, 6])
}

// 还原（SW_RESTORE=9）
fn restore(win) {
    dl_call(std.xgui.api_sym("ShowWindow"), [win, 9])
}

// 置前（SetForegroundWindow）
fn bring_to_front(win) {
    dl_call(std.xgui.api_sym("SetForegroundWindow"), [win])
}

// 顶层置顶开关（SetWindowPos：HWND_TOPMOST=-1 / HWND_NOTOPMOST=-2，SWP_NOMOVE|NOSIZE=3）
fn set_topmost(win, on) {
    let after = -2;
    if on {
        after = -1;
    }
    dl_call(std.xgui.api_sym("SetWindowPos"), [win, after, 0, 0, 0, 0, 3])
}

// 屏幕尺寸（GetSystemMetrics SM_CXSCREEN=0 / SM_CYSCREEN=1），返回 [宽, 高]
fn screen_size() {
    let m = std.xgui.api_sym("GetSystemMetrics");
    [dl_call(m, [0]), dl_call(m, [1])]
}

// 设置窗口图标（path 为 .ico 文件）
fn icon(win, path) {
    // LoadImageW(NULL, path, IMAGE_ICON=1, 32,32, LR_LOADFROMFILE=16)
    let hico = dl_call(std.xgui.api_sym("LoadImageW"), [0, dl_wstr(path), 1, 32, 32, 16]);
    if hico != 0 {
        // WM_SETICON=128：ICON_BIG=1 / ICON_SMALL=0
        let sm = std.xgui.api_sym("SendMessageW");
        dl_call(sm, [win, 128, 1, hico]);
        dl_call(sm, [win, 128, 0, hico]);
    }
}

// 设置窗口背景色（CreateSolidBrush + SetClassLongPtrW GCLP_HBRBACKGROUND=-10 + 重绘）
fn bg_color(win, r, g, b) {
    let rgb = r + g * 256 + b * 65536;
    let br = dl_call(dl_sym(dl_open("gdi32.dll"), "CreateSolidBrush"), [rgb]);
    let u = dl_open("user32.dll");
    dl_call(dl_sym(u, "SetClassLongPtrW"), [win, -10, br]);
    dl_call(dl_sym(u, "InvalidateRect"), [win, 0, 1])
}
