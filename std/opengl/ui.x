// std.opengl/ui.x —— 光标控制与窗口内文字（GDI 叠加在 GL 前缓冲上）
// 用法：
//   std.opengl.cursor_hide(); std.opengl.capture(win);   // FPS 相机式锁定
//   ... swap(); std.opengl.draw_text(8, 8, "fps 60", 1.0, 1.0, 1.0);  // swap 后画字
//   std.opengl.release_capture(); std.opengl.cursor_show();  // 退出前恢复
// 注意：draw_text 必须在 swap() 之后调用（画在前缓冲，下次 swap 被覆盖，需每帧重画）。

// 内部：user32 导出函数地址
fn _user_sym(name) {
    return dl_sym(std.opengl.user, name);
}

// 隐藏光标（ShowCursor 计数制，hide/show 必须配对）
fn cursor_hide() {
    dl_call(std.opengl._user_sym("ShowCursor"), [0]);
}

// 显示光标
fn cursor_show() {
    dl_call(std.opengl._user_sym("ShowCursor"), [1]);
}

// 内部：取窗口客户区在屏幕坐标系下的矩形（native 缓冲，RECT 4 个 i32）
// ClipCursor 传客户区坐标是错的（窗口不在原点时钳错位置），必须 ClientToScreen 换算
fn _clip_rect(win) {
    let rect = nat_alloc(16);   // RECT: left/top/right/bottom 4 个 i32
    let pt = nat_alloc(8);      // POINT: x/y
    dl_call(std.opengl._user_sym("GetClientRect"), [win, rect]);
    let w = nat_get_i32(rect, 2);
    let h = nat_get_i32(rect, 3);
    nat_set_i32(pt, 0, 0);
    nat_set_i32(pt, 4, 0);
    dl_call(std.opengl._user_sym("ClientToScreen"), [win, pt]);
    nat_set_i32(rect, 0, nat_get_i32(pt, 0));
    nat_set_i32(rect, 1, nat_get_i32(pt, 4));
    nat_set_i32(rect, 2, nat_get_i32(pt, 0) + w);
    nat_set_i32(rect, 3, nat_get_i32(pt, 4) + h);
    return rect;
}

// 把光标限制在窗口客户区内（FPS 捕获）
fn capture(win) {
    dl_call(std.opengl._user_sym("ClipCursor"), [std.opengl._clip_rect(win)]);
    return 1;
}

// 解除光标限制（ClipCursor(NULL)）
fn release_capture() {
    dl_call(std.opengl._user_sym("ClipCursor"), [0]);
}

// 光标回中：把光标移到客户区正中央（FPS 相机每帧相对增量用）
// 返回 [cx, cy]（屏幕坐标），供 dx = x - cx 计算相对转动量
fn center_cursor(win) {
    let rect = std.opengl._clip_rect(win);
    let cx = (nat_get_i32(rect, 0) + nat_get_i32(rect, 2)) / 2;
    let cy = (nat_get_i32(rect, 1) + nat_get_i32(rect, 3)) / 2;
    dl_call(std.opengl._user_sym("SetCursorPos"), [cx, cy]);
    return [cx, cy];
}

// 在窗口客户区 (x,y)（左上原点，屏幕坐标）画一行文字，r/g/b ∈ [0,1]
// 注意：GDI 文字画不上 ICD 加速的 GL 前缓冲（实测无效），窗口内文字请用
// std.xgui.label 叠加子控件 + text_set 更新。
fn draw_text(x, y, s, r, g, b) {
    let ir = to_int(r * 255.0);
    let ig = to_int(g * 255.0);
    let ib = to_int(b * 255.0);
    let color = ir + ig * 256 + ib * 65536;   // COLORREF: 0x00bbggrr
    dl_call(std.opengl._gdi_sym("SetTextColor"), [std.opengl.hdc, color]);
    dl_call(std.opengl._gdi_sym("SetBkMode"), [std.opengl.hdc, 1]);   // TRANSPARENT
    dl_call(std.opengl._gdi_sym("TextOutA"), [std.opengl.hdc, x, y, s, len(s)]);
}

// 更新子控件文本（如 std.xgui.label 创建的 FPS 标签；WM_SETTEXT=12）
fn text_set(ctrl, s) {
    dl_call(std.opengl._user_sym("SendMessageW"), [ctrl, 12, 0, dl_wstr(s)]);
}
