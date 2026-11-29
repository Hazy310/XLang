// widgets.x —— 控件创建（系统预定义类，零回调）
// 按钮/标签/输入框/多行/密码/只读/复选/单选/分组框/下拉/列表/进度条/滑块/位图
// 需要公共控件的 progressbar/slider 内部先调 comctl32!InitCommonControls

// 按钮，返回句柄（id 为控件编号，事件里 ev["ctrl"] 即它）
fn button(parent, id, text, x, y, w, h) {
    std.xgui.ctrl_w(parent, "BUTTON", text, x, y, w, h, id)
}

// 文本标签
fn label(parent, id, text, x, y, w, h) {
    std.xgui.ctrl_w(parent, "STATIC", text, x, y, w, h, id)
}

// 单行输入框
fn edit(parent, id, text, x, y, w, h) {
    std.xgui.ctrl_w(parent, "EDIT", text, x, y, w, h, id)
}

// 多行输入框（ES_MULTILINE|ES_AUTOVSCROLL|ES_WANTRETURN|WS_VSCROLL = 2102340）
fn edit_ml(parent, id, text, x, y, w, h) {
    std.xgui.ctrl_w_st(parent, "EDIT", text, x, y, w, h, id, 2102340)
}

// 密码输入框（ES_PASSWORD=32）
fn edit_password(parent, id, text, x, y, w, h) {
    std.xgui.ctrl_w_st(parent, "EDIT", text, x, y, w, h, id, 32)
}

// 只读输入框（ES_READONLY=2048）
fn edit_readonly(parent, id, text, x, y, w, h) {
    std.xgui.ctrl_w_st(parent, "EDIT", text, x, y, w, h, id, 2048)
}

// 切换输入框只读态（EM_SETREADONLY=207，on=1 只读 / 0 可写）
fn set_readonly(ctrl, on) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 207, on, 0])
}

// 复选框（BS_AUTOCHECKBOX=0x3；注意 0x2 是 BS_CHECKBOX 手动挡，点击不自动切换）；取值用 check_get
fn checkbox(parent, id, text, x, y, w, h) {
    std.xgui.ctrl_w_st(parent, "BUTTON", text, x, y, w, h, id, 3)
}

// 复选框状态（BM_GETCHECK=240：1 勾选 / 0 未勾）
fn check_get(ctrl) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 240, 0, 0])
}

// 设置复选框状态（BM_SETCHECK=241）
fn check_set(ctrl, on) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 241, on, 0])
}

// 单选按钮（BS_AUTORADIOBUTTON=9；同组互斥需放进 groupbox 或按窗口分组）
fn radio(parent, id, text, x, y, w, h) {
    std.xgui.ctrl_w_st(parent, "BUTTON", text, x, y, w, h, id, 9)
}

// 分组框（BS_GROUPBOX=7，纯装饰容器）
fn groupbox(parent, id, text, x, y, w, h) {
    std.xgui.ctrl_w_st(parent, "BUTTON", text, x, y, w, h, id, 7)
}

// 下拉框（CBS_DROPDOWNLIST=3 + CBS_HASSTRINGS=1024：只读标准下拉）
fn combobox(parent, id, x, y, w, h) {
    std.xgui.ctrl_w_st(parent, "COMBOBOX", "", x, y, w, h, id, 3 + 1024)
}

// 列表框
fn listbox(parent, id, x, y, w, h) {
    std.xgui.ctrl_w(parent, "LISTBOX", "", x, y, w, h, id)
}

// 内部：确保公共控件已初始化（InitCommonControls 无参，幂等）
fn _init_comctl() {
    let c = dl_open("comctl32.dll");
    dl_call(dl_sym(c, "InitCommonControls"), [])
}

// 进度条（msctls_progress32；设值用 progress_set）
fn progressbar(parent, id, x, y, w, h) {
    std.xgui._init_comctl();
    std.xgui.ctrl_w(parent, "msctls_progress32", "", x, y, w, h, id)
}

// 进度条设范围与当前值（PBM_SETRANGE=1025 lParam=min+max*65536；PBM_SETPOS=1026）
fn progress_set(ctrl, pos, max) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 1025, 0, max * 65536]);
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 1026, pos, 0])
}

// 滑块（msctls_trackbar32；取值 slider_get / 设值 slider_set）
fn slider(parent, id, min, max, x, y, w, h) {
    std.xgui._init_comctl();
    let ctrl = std.xgui.ctrl_w(parent, "msctls_trackbar32", "", x, y, w, h, id);
    // TBM_SETRANGE=0x406=1030（wParam=重绘1，lParam=min+max*65536）
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 1030, 1, min + max * 65536]);
    ctrl
}

// 滑块当前值（TBM_GETPOS=1024）
fn slider_get(ctrl) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 1024, 0, 0])
}

// 滑块设值（TBM_SETPOS=0x405=1029，wParam=重绘1）
fn slider_set(ctrl, pos) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 1029, 1, pos])
}

// 位图图片（STATIC + SS_BITMAP=14；path 为 .bmp/.ico 文件）
fn bitmap(parent, id, path, x, y, w, h) {
    let ctrl = std.xgui.ctrl_w_st(parent, "STATIC", "", x, y, w, h, id, 14);
    // LoadImageW(NULL, path, IMAGE_BITMAP=0, 0,0, LR_LOADFROMFILE=16)
    let hbm = dl_call(std.xgui.api_sym("LoadImageW"), [0, dl_wstr(path), 0, 0, 0, 16]);
    if hbm != 0 {
        // STM_SETIMAGE=370，wParam=IMAGE_BITMAP=0
        dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 370, 0, hbm]);
    }
    ctrl
}
