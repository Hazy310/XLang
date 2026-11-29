// guix.x —— XLang 真窗口 GUI 库（控件全用 dl_* 调 Win32 系统预定义类，无需回调）
// 依赖内置：win_create / win_next（主窗口 + 事件）；控件/文本/显示/关闭全 dl_*
// 注意：模块内函数互调必须全路径 std.guix.xxx

// 常量（十进制）：WS_CHILD|WS_VISIBLE = 1342177280

// 内部：调 user32 导出函数
fn api_sym(name) {
    let u = dl_open("user32.dll");
    dl_sym(u, name)
}

// 创建窗口（Rust 内置，自带 WndProc + 事件队列）
fn window(title, w, h) {
    win_create(title, w, h)
}

// 显示窗口（ShowWindow, SW_SHOW=5）
fn show(hwnd) {
    let f = std.guix.api_sym("ShowWindow");
    dl_call(f, [hwnd, 5])
}

// 取下一个事件 dict {type, ctrl}（阻塞轮询）
fn next(hwnd) {
    win_next(hwnd)
}

// 创建子控件（系统预定义类，无需回调）
fn ctrl_w(parent, cls, text, x, y, w, h, id) {
    let f = std.guix.api_sym("CreateWindowExW");
    dl_call(f, [0, dl_wstr(cls), dl_wstr(text), 1342177280, x, y, w, h, parent, id, 0, 0])
}

// 按钮，返回控件 ID
fn button(parent, id, text, x, y, w, h) {
    std.guix.ctrl_w(parent, "BUTTON", text, x, y, w, h, id)
}
// 文本标签
fn label(parent, id, text, x, y, w, h) {
    std.guix.ctrl_w(parent, "STATIC", text, x, y, w, h, id)
}
// 输入框
fn edit(parent, id, text, x, y, w, h) {
    std.guix.ctrl_w(parent, "EDIT", text, x, y, w, h, id)
}

// 创建子控件（自定义样式叠加 WS_CHILD|WS_VISIBLE）
fn ctrl_w_st(parent, cls, text, x, y, w, h, id, style) {
    let f = std.guix.api_sym("CreateWindowExW");
    dl_call(f, [0, dl_wstr(cls), dl_wstr(text), 1342177280 + style, x, y, w, h, parent, id, 0, 0])
}

// 多行输入框（ES_MULTILINE=0x4|ES_AUTOVSCROLL=0x40|ES_WANTRETURN=0x1000|WS_VSCROLL=0x200000=2102340）
fn edit_ml(parent, id, text, x, y, w, h) {
    std.guix.ctrl_w_st(parent, "EDIT", text, x, y, w, h, id, 2102340)
}


// 设置控件文本（SetWindowTextW，2 参）
fn set_text(ctrl, text) {
    let f = std.guix.api_sym("SetWindowTextW");
    dl_call(f, [ctrl, dl_wstr(text)])
}
// 读取控件文本（GetWindowTextW，3 参）
fn get_text(ctrl) {
    let f = std.guix.api_sym("GetWindowTextW");
    let buf = win_wbuf(256);
    let n = dl_call(f, [ctrl, buf, 256]);
    dl_wcstr(buf)
}

// 设置控件/窗口字体（CreateFontW 14参 + SendMessageW WM_SETFONT=48）
fn set_font(ctrl, size, name) {
    let g = dl_open("gdi32.dll");
    let cf = dl_sym(g, "CreateFontW");
    // (-height,0,0,0,weight400,0,0,0,charset1,0,0,0,0,face)
    let hf = dl_call(cf, [0 - size, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, dl_wstr(name)]);
    let u = dl_open("user32.dll");
    let sm = dl_sym(u, "SendMessageW");
    dl_call(sm, [ctrl, 48, hf, 1]);
}
// 移动/缩放控件（MoveWindow 5参）
fn move_ctrl(ctrl, x, y, w, h) {
    let u = dl_open("user32.dll");
    let m = dl_sym(u, "MoveWindow");
    dl_call(m, [ctrl, x, y, w, h, 1]);
}
// 聚焦控件（SetFocus 1参）
fn focus(ctrl) {
    let u = dl_open("user32.dll");
    let f = dl_sym(u, "SetFocus");
    dl_call(f, [ctrl]);
}
// 启用/禁用控件（EnableWindow 2参，on=1启用/0禁用）
fn enable(ctrl, on) {
    let u = dl_open("user32.dll");
    let e = dl_sym(u, "EnableWindow");
    dl_call(e, [ctrl, on]);
}

// 设置窗口图标（LoadImageW + SendMessageW；path 为 .ico 路径，放 exe 目录）
fn icon(hwnd, path) {
    let u = dl_open("user32.dll");
    let li = dl_sym(u, "LoadImageW");
    // LoadImageW(NULL, path, IMAGE_ICON=1, 32,32, LR_LOADFROMFILE=16)
    let hico = dl_call(li, [0, dl_wstr(path), 1, 32, 32, 16]);
    if hico != 0 {
        let sm = dl_sym(u, "SendMessageW");
        // WM_SETICON=128, ICON_BIG=1 / ICON_SMALL=0
        dl_call(sm, [hwnd, 128, 1, hico]);
        dl_call(sm, [hwnd, 128, 0, hico]);
    }
}

// 设置窗口背景颜色（CreateSolidBrush + SetClassLongPtrW(GCLP_HBRBACKGROUND=-10) + 重绘）
fn bg_color(hwnd, r, g, b) {
    let gd = dl_open("gdi32.dll");
    let cb = dl_sym(gd, "CreateSolidBrush");
    let rgb = r + g * 256 + b * 65536;
    let br = dl_call(cb, [rgb]);
    let u = dl_open("user32.dll");
    let scl = dl_sym(u, "SetClassLongPtrW");
    dl_call(scl, [hwnd, -10, br]);
    let ir = dl_sym(u, "InvalidateRect");
    dl_call(ir, [hwnd, 0, 1]);
}

// 关闭并销毁窗口（DestroyWindow，1 参）
fn close(hwnd) {
    let f = std.guix.api_sym("DestroyWindow");
    dl_call(f, [hwnd])
}

// ===== 菜单 =====
// 创建窗口菜单：items 为 [顶层文本, [子项...]] 数组；"-" 为分隔符
// 子项 ID=(顶层序号+1)*10 + 子项序号（文件=10: 新建11/打开12/退出13, 编辑=20: 复制21/粘贴22...）
fn menu(parent, items) {
    let u = std.guix.api_sym("CreateMenu");
    let hmenu = dl_call(u, []);
    let u2 = dl_open("user32.dll");
    let ap = dl_sym(u2, "AppendMenuW");
    let cm = dl_sym(u2, "CreatePopupMenu");
    let n = len(items);
    let i = 0;
    while i < n {
        let pair = items[i];
        let label = pair[0];
        let subs = pair[1];
        let hpop = dl_call(cm, []);
        let m = len(subs);
        let j = 0;
        while j < m {
            let sl = subs[j];
            if sl == "-" {
                // MF_SEPARATOR=0x800
                dl_call(ap, [hpop, 2048, 0, 0]);
            } else {
                // MF_STRING=0
                dl_call(ap, [hpop, 0, (i + 1) * 10 + j + 1, dl_wstr(sl)]);
            }
            j = j + 1;
        }
        // MF_POPUP=0x10
        dl_call(ap, [hmenu, 16, hpop, dl_wstr(label)]);
        i = i + 1;
    }
    let sm = dl_sym(u2, "SetMenu");
    dl_call(sm, [parent, hmenu]);
    hmenu
}

// 窗口标题（SetWindowTextW）
fn set_title(win, str) {
    std.guix.set_text(win, str)
}

// 窗口移动/缩放（MoveWindow 5参）
fn resize(win, x, y, w, h) {
    std.guix.move_ctrl(win, x, y, w, h)
}

// 窗口最大化（SW_MAXIMIZE=3）
fn maximize(win) {
    let u = std.guix.api_sym("ShowWindow");
    dl_call(u, [win, 3])
}
// 窗口最小化（SW_MINIMIZE=6）
fn minimize(win) {
    let u = std.guix.api_sym("ShowWindow");
    dl_call(u, [win, 6])
}
// 窗口还原（SW_RESTORE=9）
fn restore(win) {
    let u = std.guix.api_sym("ShowWindow");
    dl_call(u, [win, 9])
}
// 隐藏窗口（SW_HIDE=0）；显示用 show
fn hide(win) {
    let u = std.guix.api_sym("ShowWindow");
    dl_call(u, [win, 0])
}

// 窗口置前（SetForegroundWindow）
fn bring_to_front(win) {
    let u = std.guix.api_sym("SetForegroundWindow");
    dl_call(u, [win])
}

// 消息框（非模态）：弹出小窗口显示文本，点"确定"关闭；内部轮询泵全部窗口消息，不阻塞主窗口
fn msgbox(parent, title, text, flags) {
    win_flush(parent);  // 清主窗口待处理事件，防残留触发连锁
    let u = std.guix.api_sym("MessageBoxW");
    dl_call(u, [parent, dl_wstr(text), dl_wstr(title), flags])
}

// 下拉框（COMBOBOX 系统类，CBS_DROPDOWNLIST=3 + CBS_HASSTRINGS=0x400=1024：只读标准下拉）
fn combobox(parent, id, x, y, w, h) {
    std.guix.ctrl_w_st(parent, "COMBOBOX", "", x, y, w, h, id, 3 + 1024)
}
// 列表框（LISTBOX 系统类）
fn listbox(parent, id, x, y, w, h) {
    std.guix.ctrl_w(parent, "LISTBOX", "", x, y, w, h, id)
}
// 向下拉框添加项（CB_ADDSTRING=323），并默认选中第一项（CB_SETCURSEL=327）
fn combo_add(ctrl, str) {
    let u = std.guix.api_sym("SendMessageW");
    dl_call(u, [ctrl, 323, len(str), dl_wstr(str)])
}
// 向列表框添加项（LB_ADDSTRING=0x0180=384）
fn list_add(ctrl, str) {
    let u = std.guix.api_sym("SendMessageW");
    dl_call(u, [ctrl, 384, 0, dl_wstr(str)])
}
// 取下拉框当前选中项索引（CB_GETCURSEL=327）
fn combo_sel(ctrl) {
    let u = std.guix.api_sym("SendMessageW");
    dl_call(u, [ctrl, 327, 0, 0])
}
// 取下拉框指定索引的文本（CB_GETLBTEXT=324）
fn combo_text(ctrl, idx) {
    let u = std.guix.api_sym("SendMessageW");
    let buf = win_wbuf(256);
    dl_call(u, [ctrl, 324, idx, buf]);
    dl_wcstr(buf)
}
