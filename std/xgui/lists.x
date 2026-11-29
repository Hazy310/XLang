// lists.x —— 下拉框/列表框条目操作（SendMessageW 消息封装）
// 修正 guix.x：补齐 combo_set（327 是 GETCURSEL，SETCURSEL 是 328）与 list 取选中/文本/计数/清空/删除

// ===== 下拉框 =====

// 添加项（CB_ADDSTRING=323）
fn combo_add(ctrl, str) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 323, 0, dl_wstr(str)])
}

// 设当前选中索引（CB_SETCURSEL=0x14E=334）
fn combo_set(ctrl, idx) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 334, idx, 0])
}

// 当前选中索引（CB_GETCURSEL=327，未选中返回 -1）
fn combo_sel(ctrl) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 327, 0, 0])
}

// 指定索引的文本（CB_GETLBTEXT=0x148=328；guix.x 误用 324=CB_DELETESTRING，取文本变删条目）
fn combo_text(ctrl, idx) {
    let buf = win_wbuf(256);
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 328, idx, buf]);
    dl_wcstr(buf)
}

// 项数（CB_GETCOUNT=326）
fn combo_count(ctrl) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 326, 0, 0])
}

// 清空全部项（CB_RESETCONTENT=331）
fn combo_clear(ctrl) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 331, 0, 0])
}

// ===== 列表框 =====

// 添加项（LB_ADDSTRING=384）
fn list_add(ctrl, str) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 384, 0, dl_wstr(str)])
}

// 当前选中索引（LB_GETCURSEL=392，未选中返回 -1）
fn list_sel(ctrl) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 392, 0, 0])
}

// 指定索引的文本（LB_GETTEXT=0x189=393）
fn list_text(ctrl, idx) {
    let buf = win_wbuf(256);
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 393, idx, buf]);
    dl_wcstr(buf)
}

// 项数（LB_GETCOUNT=395）
fn list_count(ctrl) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 395, 0, 0])
}

// 清空全部项（LB_RESETCONTENT=388）
fn list_clear(ctrl) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 388, 0, 0])
}

// 删除指定索引项（LB_DELETESTRING=386）
fn list_del(ctrl, idx) {
    dl_call(std.xgui.api_sym("SendMessageW"), [ctrl, 386, idx, 0])
}
