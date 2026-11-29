// text.x —— 控件文本读写与字体
// 修正 guix.x 的缺陷：get_text 按实际长度分配缓冲，长文本不再截断在 256

// 控件文本长度（GetWindowTextLengthW，字符数）
fn get_text_len(ctrl) {
    dl_call(std.xgui.api_sym("GetWindowTextLengthW"), [ctrl])
}

// 读控件/窗口文本（按实际长度分配缓冲，无 256 截断）
fn get_text(ctrl) {
    let n = std.xgui.get_text_len(ctrl);
    if n <= 0 {
        return "";
    }
    let buf = win_wbuf(n + 2);
    dl_call(std.xgui.api_sym("GetWindowTextW"), [ctrl, buf, n + 1]);
    dl_wcstr(buf)
}

// 设置控件/窗口文本
fn set_text(ctrl, text) {
    dl_call(std.xgui.api_sym("SetWindowTextW"), [ctrl, dl_wstr(text)])
}

// 设置控件/窗口字体（CreateFontW + WM_SETFONT=48；size 为像素高，name 如 "微软雅黑"）
fn set_font(ctrl, size, name) {
    let cf = dl_sym(dl_open("gdi32.dll"), "CreateFontW");
    // (-height,0,0,0,weight400,italic0,underline0,strikeout0,charset1,0,0,0,0,face)
    let hf = dl_call(cf, [0 - size, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, dl_wstr(name)]);
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 48, hf, 1])
}
