// gdip.x —— GDI+ 绘图（gdiplus.dll，抗锯齿/渐变/曲线/图片/alpha；立即模式）
// 两套用法：
//  1) 便捷式：gdip_xxx(win, ...) 每次自建 GpGraphics，画完即销毁。
//  2) 会话式：gp_get(win) 取 GpGraphics → 可 gp_clip 设裁剪区 / 多个 gp_* 绘制 → gp_put(win, gp)。
//     裁剪、半透明叠加等需要在同一 graphics 内连续调用时用会话式。
// 重绘：主窗口 WM_PAINT 会由运行时投递 {"type":"paint"} 事件，配合 std.xgui.loop(win, redraw)
//       重放绘制即可（见 event.x）。
// 使用前必须先调用一次 gdip_init() 取得 token（GDI+ 全局初始化），退出时用 gdip_end(token)。
// 颜色为 ARGB（A 固定 255）：r/g/b 均 0-255，内部按 4278190080 + r*65536 + g*256 + b。
// 依赖内置：dl_open/dl_sym/dl_call/dl_callf/nat_alloc/nat_set_i32/nat_set_f32/nat_get_i32/
//           nat_get_i64/dl_wstr；复用 std.xgui.api_sym。GDI+ 的 REAL 参数走 dl_callf 的 'f' 位（XMM 寄存器）。

// 内部：取 gdiplus 导出函数地址
fn _gp(sym) {
    dl_sym(dl_open("gdiplus.dll"), sym)
}

// 内部：RGB -> ARGB（A=255）
fn _gp_rgb(r, g, b) {
    4278190080 + r * 65536 + g * 256 + b
}

// 内部：ARGB（a 为透明度 0-255，0 全透明 255 不透明）
fn _gp_rgb_a(a, r, g, b) {
    a * 16777216 + r * 65536 + g * 256 + b
}

// 内部：把坐标数组 xs/ys 打包成 n 个 GpPointF（每个 REAL 对，8 字节）
fn _gp_pts(xs, ys, n) {
    let buf = nat_alloc(n * 8);
    let i = 0;
    while i < n {
        nat_set_f32(buf, i * 8, xs[i]);
        nat_set_f32(buf, i * 8 + 4, ys[i]);
        i = i + 1;
    }
    buf
}

// 初始化 GDI+，成功返回 token（>0），失败返回 0；须在绘图前调用一次
fn gdip_init() {
    let inp = nat_alloc(24);            // GdiplusStartupInput：版本1 + 其余 0
    nat_set_i32(inp, 0, 1);             // GdiplusVersion = 1
    let tok = nat_alloc(8);
    let st = dl_callf("iii", std.xgui._gp("GdiplusStartup"), [tok, inp, 0]);
    if st != 0 {
        return 0;
    }
    nat_get_i64(tok, 0)
}

// 关闭 GDI+（token 由 gdip_init 返回）
fn gdip_end(token) {
    dl_callf("i", std.xgui._gp("GdiplusShutdown"), [token])
}

// 内部：由窗口 DC 建 GpGraphics（开抗锯齿）
fn _gp_graphics(dc) {
    let slot = nat_alloc(8);
    dl_callf("ii", std.xgui._gp("GdipCreateFromHDC"), [dc, slot]);
    let g = nat_get_i64(slot, 0);
    dl_callf("ii", std.xgui._gp("GdipSetSmoothingMode"), [g, 4]);   // SmoothingModeAntiAlias=4
    g
}

// 内部：建画笔（width 为线宽像素）
fn _gp_pen(color, width) {
    let slot = nat_alloc(8);
    dl_callf("ifii", std.xgui._gp("GdipCreatePen1"), [color, width, 2, slot]);   // UnitPixel=2
    nat_get_i64(slot, 0)
}

// 内部：建纯色填充画刷
fn _gp_fillbrush(color) {
    let slot = nat_alloc(8);
    dl_callf("ii", std.xgui._gp("GdipCreateSolidFill"), [color, slot]);
    nat_get_i64(slot, 0)
}

// 直线
fn gdip_line(win, x1, y1, x2, y2, r, g, b, width) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let gp = std.xgui._gp_graphics(dc);
    let pn = std.xgui._gp_pen(std.xgui._gp_rgb(r, g, b), width);
    dl_callf("iiffff", std.xgui._gp("GdipDrawLine"), [gp, pn, x1, y1, x2, y2]);
    dl_callf("i", std.xgui._gp("GdipDeletePen"), [pn]);
    dl_callf("i", std.xgui._gp("GdipDeleteGraphics"), [gp]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc])
}

// 空心矩形（描边）
fn gdip_rect(win, x, y, w, h, r, g, b, width) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let gp = std.xgui._gp_graphics(dc);
    let pn = std.xgui._gp_pen(std.xgui._gp_rgb(r, g, b), width);
    dl_callf("iiffff", std.xgui._gp("GdipDrawRectangle"), [gp, pn, x, y, w, h]);
    dl_callf("i", std.xgui._gp("GdipDeletePen"), [pn]);
    dl_callf("i", std.xgui._gp("GdipDeleteGraphics"), [gp]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc])
}

// 填充矩形
fn gdip_rect_fill(win, x, y, w, h, r, g, b) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let gp = std.xgui._gp_graphics(dc);
    let br = std.xgui._gp_fillbrush(std.xgui._gp_rgb(r, g, b));
    dl_callf("iiffff", std.xgui._gp("GdipFillRectangle"), [gp, br, x, y, w, h]);
    dl_callf("i", std.xgui._gp("GdipDeleteBrush"), [br]);
    dl_callf("i", std.xgui._gp("GdipDeleteGraphics"), [gp]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc])
}

// 空心椭圆
fn gdip_ellipse(win, x, y, w, h, r, g, b, width) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let gp = std.xgui._gp_graphics(dc);
    let pn = std.xgui._gp_pen(std.xgui._gp_rgb(r, g, b), width);
    dl_callf("iiffff", std.xgui._gp("GdipDrawEllipse"), [gp, pn, x, y, w, h]);
    dl_callf("i", std.xgui._gp("GdipDeletePen"), [pn]);
    dl_callf("i", std.xgui._gp("GdipDeleteGraphics"), [gp]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc])
}

// 填充椭圆
fn gdip_ellipse_fill(win, x, y, w, h, r, g, b) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let gp = std.xgui._gp_graphics(dc);
    let br = std.xgui._gp_fillbrush(std.xgui._gp_rgb(r, g, b));
    dl_callf("iiffff", std.xgui._gp("GdipFillEllipse"), [gp, br, x, y, w, h]);
    dl_callf("i", std.xgui._gp("GdipDeleteBrush"), [br]);
    dl_callf("i", std.xgui._gp("GdipDeleteGraphics"), [gp]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc])
}

// 圆弧：外接矩形 (x,y,w,h)，start/sweep 为起止角（度，浮点亦可）
fn gdip_arc(win, x, y, w, h, start, sweep, r, g, b, width) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let gp = std.xgui._gp_graphics(dc);
    let pn = std.xgui._gp_pen(std.xgui._gp_rgb(r, g, b), width);
    dl_callf("iiffffff", std.xgui._gp("GdipDrawArc"), [gp, pn, x, y, w, h, start, sweep]);
    dl_callf("i", std.xgui._gp("GdipDeletePen"), [pn]);
    dl_callf("i", std.xgui._gp("GdipDeleteGraphics"), [gp]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc])
}

// 线性渐变填充矩形：(r1,g1,b1) 在顶部 -> (r2,g2,b2) 在底部
fn gdip_rect_grad(win, x, y, w, h, r1, g1, b1, r2, g2, b2) {
    let p1 = nat_alloc(8);
    nat_set_i32(p1, 0, x);
    nat_set_i32(p1, 4, y);
    let p2 = nat_alloc(8);
    nat_set_i32(p2, 0, x);
    nat_set_i32(p2, 4, y + h);
    let slot = nat_alloc(8);
    dl_callf("iiiiii", std.xgui._gp("GdipCreateLineBrush"),
        [p1, p2, std.xgui._gp_rgb(r1, g1, b1), std.xgui._gp_rgb(r2, g2, b2), 4, slot]);   // WrapModeClamp=4
    let br = nat_get_i64(slot, 0);
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let gp = std.xgui._gp_graphics(dc);
    dl_callf("iiffff", std.xgui._gp("GdipFillRectangle"), [gp, br, x, y, w, h]);
    dl_callf("i", std.xgui._gp("GdipDeleteBrush"), [br]);
    dl_callf("i", std.xgui._gp("GdipDeleteGraphics"), [gp]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc])
}

// 用纯色清空整个客户区
fn gdip_clear(win, r, g, b) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let gp = std.xgui._gp_graphics(dc);
    dl_callf("ii", std.xgui._gp("GdipGraphicsClear"), [gp, std.xgui._gp_rgb(r, g, b)]);
    dl_callf("i", std.xgui._gp("GdipDeleteGraphics"), [gp]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc])
}

// ===== 会话式（GpGraphics 复用；裁剪/alpha 叠加等需在同一 graphics 内生效）=====

// 取窗口 GpGraphics（开抗锯齿）；配合 gp_put 归还
fn gp_get(win) {
    let slot = nat_alloc(8);
    dl_callf("ii", std.xgui._gp("GdipCreateFromHWND"), [win, slot]);
    let g = nat_get_i64(slot, 0);
    dl_callf("ii", std.xgui._gp("GdipSetSmoothingMode"), [g, 4]);
    g
}

// 归还 GpGraphics
fn gp_put(win, gp) {
    dl_callf("i", std.xgui._gp("GdipDeleteGraphics"), [gp])
}

// 直线（gp 版）
fn gp_line(gp, x1, y1, x2, y2, r, g, b, width) {
    let pn = std.xgui._gp_pen(std.xgui._gp_rgb(r, g, b), width);
    dl_callf("iiffff", std.xgui._gp("GdipDrawLine"), [gp, pn, x1, y1, x2, y2]);
    dl_callf("i", std.xgui._gp("GdipDeletePen"), [pn])
}

// 虚线（gp 版）：dash 0=实线 1=虚线 2=点线 3=点划线 4=双点划线（GpDashStyle）
fn gp_line_dash(gp, x1, y1, x2, y2, r, g, b, width, dash) {
    let pn = std.xgui._gp_pen(std.xgui._gp_rgb(r, g, b), width);
    dl_callf("ii", std.xgui._gp("GdipSetPenDashStyle"), [pn, dash]);
    dl_callf("iiffff", std.xgui._gp("GdipDrawLine"), [gp, pn, x1, y1, x2, y2]);
    dl_callf("i", std.xgui._gp("GdipDeletePen"), [pn])
}

// 矩形描边（gp 版）
fn gp_rect(gp, x, y, w, h, r, g, b, width) {
    let pn = std.xgui._gp_pen(std.xgui._gp_rgb(r, g, b), width);
    dl_callf("iiffff", std.xgui._gp("GdipDrawRectangle"), [gp, pn, x, y, w, h]);
    dl_callf("i", std.xgui._gp("GdipDeletePen"), [pn])
}

// 矩形填充（gp 版，alpha 半透明：a 0-255）
fn gp_rect_fill(gp, x, y, w, h, a, r, g, b) {
    let br = std.xgui._gp_fillbrush(std.xgui._gp_rgb_a(a, r, g, b));
    dl_callf("iiffff", std.xgui._gp("GdipFillRectangle"), [gp, br, x, y, w, h]);
    dl_callf("i", std.xgui._gp("GdipDeleteBrush"), [br])
}

// 椭圆描边（gp 版）
fn gp_ellipse(gp, x, y, w, h, r, g, b, width) {
    let pn = std.xgui._gp_pen(std.xgui._gp_rgb(r, g, b), width);
    dl_callf("iiffff", std.xgui._gp("GdipDrawEllipse"), [gp, pn, x, y, w, h]);
    dl_callf("i", std.xgui._gp("GdipDeletePen"), [pn])
}

// 椭圆填充（gp 版，alpha 半透明：a 0-255）
fn gp_ellipse_fill(gp, x, y, w, h, a, r, g, b) {
    let br = std.xgui._gp_fillbrush(std.xgui._gp_rgb_a(a, r, g, b));
    dl_callf("iiffff", std.xgui._gp("GdipFillEllipse"), [gp, br, x, y, w, h]);
    dl_callf("i", std.xgui._gp("GdipDeleteBrush"), [br])
}

// 圆弧（gp 版）：外接矩形 (x,y,w,h)，start/sweep 为起止角（度）
fn gp_arc(gp, x, y, w, h, start, sweep, r, g, b, width) {
    let pn = std.xgui._gp_pen(std.xgui._gp_rgb(r, g, b), width);
    dl_callf("iiffffff", std.xgui._gp("GdipDrawArc"), [gp, pn, x, y, w, h, start, sweep]);
    dl_callf("i", std.xgui._gp("GdipDeletePen"), [pn])
}

// 设置裁剪区为矩形 (x,y,w,h)：此后绘制只在该区域内生效（同一 graphics 内有效）
fn gp_clip(gp, x, y, w, h) {
    dl_callf("iffffi", std.xgui._gp("GdipSetClipRect"), [gp, x, y, w, h, 0])   // CombineModeReplace=0
}

// 取消裁剪区
fn gp_clip_off(gp) {
    dl_callf("i", std.xgui._gp("GdipResetClip"), [gp])
}

// 平滑曲线：xs/ys 为点坐标数组，n 点数，tension 张力（0.5 常用）
fn gp_curve(gp, xs, ys, n, tension, r, g, b, width) {
    let pts = std.xgui._gp_pts(xs, ys, n);
    let pn = std.xgui._gp_pen(std.xgui._gp_rgb(r, g, b), width);
    dl_callf("iiiif", std.xgui._gp("GdipDrawCurve2"), [gp, pn, pts, n, tension]);
    dl_callf("i", std.xgui._gp("GdipDeletePen"), [pn])
}

// 闭合曲线（gp 版）：首尾自动相连
fn gp_curve_closed(gp, xs, ys, n, tension, r, g, b, width) {
    let pts = std.xgui._gp_pts(xs, ys, n);
    let pn = std.xgui._gp_pen(std.xgui._gp_rgb(r, g, b), width);
    dl_callf("iiiif", std.xgui._gp("GdipDrawClosedCurve2"), [gp, pn, pts, n, tension]);
    dl_callf("i", std.xgui._gp("GdipDeletePen"), [pn])
}

// 三次贝塞尔曲线（gp 版）：起止点 + 两个控制点
fn gp_bezier(gp, x1, y1, x2, y2, x3, y3, x4, y4, r, g, b, width) {
    let pn = std.xgui._gp_pen(std.xgui._gp_rgb(r, g, b), width);
    dl_callf("iiffffffff", std.xgui._gp("GdipDrawBezier"), [gp, pn, x1, y1, x2, y2, x3, y3, x4, y4]);
    dl_callf("i", std.xgui._gp("GdipDeletePen"), [pn])
}

// 闭合多边形描边（gp 版）
fn gp_poly(gp, xs, ys, n, r, g, b, width) {
    let pts = std.xgui._gp_pts(xs, ys, n);
    let pn = std.xgui._gp_pen(std.xgui._gp_rgb(r, g, b), width);
    dl_callf("iiii", std.xgui._gp("GdipDrawPolygon"), [gp, pn, pts, n]);
    dl_callf("i", std.xgui._gp("GdipDeletePen"), [pn])
}

// 多边形填充（gp 版，alpha 半透明：a 0-255）
fn gp_poly_fill(gp, xs, ys, n, a, r, g, b) {
    let pts = std.xgui._gp_pts(xs, ys, n);
    let br = std.xgui._gp_fillbrush(std.xgui._gp_rgb_a(a, r, g, b));
    dl_callf("iiiii", std.xgui._gp("GdipFillPolygon"), [gp, br, pts, n, 0]);   // FillModeAlternate=0
    dl_callf("i", std.xgui._gp("GdipDeleteBrush"), [br])
}

// 图片：在 (x,y) 按原始尺寸绘制（img 由 gdip_image_load 得到）
fn gp_image(gp, img, x, y) {
    dl_callf("iiii", std.xgui._gp("GdipDrawImageI"), [gp, img, x, y])
}

// 图片：缩放到矩形 (x,y,w,h)
fn gp_image_rect(gp, img, x, y, w, h) {
    dl_callf("iiiiii", std.xgui._gp("GdipDrawImageRectI"), [gp, img, x, y, w, h])
}

// 文字（gp 版）：align 0=左 1=中 2=右（水平+垂直同时生效），-1 表示默认左/上
fn gp_text(gp, s, x, y, w, h, size, r, g, b, align) {
    let fam_slot = nat_alloc(8);
    dl_callf("iii", std.xgui._gp("GdipCreateFontFamilyFromName"), [dl_wstr("微软雅黑"), 0, fam_slot]);
    let fam = nat_get_i64(fam_slot, 0);
    let fnt_slot = nat_alloc(8);
    dl_callf("ifiii", std.xgui._gp("GdipCreateFont"), [fam, size, 0, 2, fnt_slot]);   // style=Regular, UnitPixel=2
    let fnt = nat_get_i64(fnt_slot, 0);
    let sf_slot = nat_alloc(8);
    dl_callf("iii", std.xgui._gp("GdipCreateStringFormat"), [0, 0, sf_slot]);
    let sf = nat_get_i64(sf_slot, 0);
    if align >= 0 {
        dl_callf("ii", std.xgui._gp("GdipSetStringFormatAlign"), [sf, align]);
        dl_callf("ii", std.xgui._gp("GdipSetStringFormatLineAlign"), [sf, align]);
    }
    let brush = std.xgui._gp_fillbrush(std.xgui._gp_rgb(r, g, b));
    let rc = nat_alloc(16);
    nat_set_f32(rc, 0, x);
    nat_set_f32(rc, 4, y);
    nat_set_f32(rc, 8, w);
    nat_set_f32(rc, 12, h);
    dl_callf("iiiiiii", std.xgui._gp("GdipDrawString"), [gp, dl_wstr(s), -1, fnt, rc, sf, brush]);
    dl_callf("i", std.xgui._gp("GdipDeleteStringFormat"), [sf]);
    dl_callf("i", std.xgui._gp("GdipDeleteBrush"), [brush]);
    dl_callf("i", std.xgui._gp("GdipDeleteFont"), [fnt]);
    dl_callf("i", std.xgui._gp("GdipDeleteFontFamily"), [fam])
}

// ===== 图片资源 =====

// 从文件加载图片，返回 GpImage 句柄（0 失败）
fn gdip_image_load(path) {
    let slot = nat_alloc(8);
    let st = dl_callf("ii", std.xgui._gp("GdipLoadImageFromFile"), [dl_wstr(path), slot]);
    if st != 0 {
        return 0;
    }
    nat_get_i64(slot, 0)
}

// 释放图片句柄
fn gdip_image_free(img) {
    dl_callf("i", std.xgui._gp("GdipDisposeImage"), [img])
}

// 图片原始宽度（像素）
fn gdip_image_w(img) {
    let out = nat_alloc(4);
    dl_callf("ii", std.xgui._gp("GdipGetImageWidth"), [img, out]);
    nat_get_i32(out, 0)
}

// 图片原始高度（像素）
fn gdip_image_h(img) {
    let out = nat_alloc(4);
    dl_callf("ii", std.xgui._gp("GdipGetImageHeight"), [img, out]);
    nat_get_i32(out, 0)
}

// 便捷：加载图片并直接画到窗口 (x,y)（原始尺寸），随后释放；返回 1 成功 0 失败
fn gdip_image(win, path, x, y) {
    let img = std.xgui.gdip_image_load(path);
    if img == 0 {
        return 0;
    }
    let gp = std.xgui.gp_get(win);
    std.xgui.gp_image(gp, img, x, y);
    std.xgui.gp_put(win, gp);
    std.xgui.gdip_image_free(img);
    1
}

// 便捷：加载图片并缩放绘制到窗口 (x,y,w,h)，随后释放；返回 1 成功 0 失败
fn gdip_image_rect(win, path, x, y, w, h) {
    let img = std.xgui.gdip_image_load(path);
    if img == 0 {
        return 0;
    }
    let gp = std.xgui.gp_get(win);
    std.xgui.gp_image_rect(gp, img, x, y, w, h);
    std.xgui.gp_put(win, gp);
    std.xgui.gdip_image_free(img);
    1
}

// ===== 便捷式：自带 GpGraphics =====

// 虚线：dash 0=实线 1=虚线 2=点线 3=点划线 4=双点划线
fn gdip_line_dash(win, x1, y1, x2, y2, r, g, b, width, dash) {
    let gp = std.xgui.gp_get(win);
    std.xgui.gp_line_dash(gp, x1, y1, x2, y2, r, g, b, width, dash);
    std.xgui.gp_put(win, gp)
}

// 半透明填充矩形（a 0-255）
fn gdip_rect_fill_a(win, x, y, w, h, a, r, g, b) {
    let gp = std.xgui.gp_get(win);
    std.xgui.gp_rect_fill(gp, x, y, w, h, a, r, g, b);
    std.xgui.gp_put(win, gp)
}

// 半透明填充椭圆（a 0-255）
fn gdip_ellipse_fill_a(win, x, y, w, h, a, r, g, b) {
    let gp = std.xgui.gp_get(win);
    std.xgui.gp_ellipse_fill(gp, x, y, w, h, a, r, g, b);
    std.xgui.gp_put(win, gp)
}

// 平滑曲线：xs/ys 为点坐标数组，n 点数，tension 张力（0.5 常用）
fn gdip_curve(win, xs, ys, n, tension, r, g, b, width) {
    let gp = std.xgui.gp_get(win);
    std.xgui.gp_curve(gp, xs, ys, n, tension, r, g, b, width);
    std.xgui.gp_put(win, gp)
}

// 三次贝塞尔曲线：起止点 + 两个控制点
fn gdip_bezier(win, x1, y1, x2, y2, x3, y3, x4, y4, r, g, b, width) {
    let gp = std.xgui.gp_get(win);
    std.xgui.gp_bezier(gp, x1, y1, x2, y2, x3, y3, x4, y4, r, g, b, width);
    std.xgui.gp_put(win, gp)
}

// 闭合多边形填充（alpha 0-255）
fn gdip_poly_fill(win, xs, ys, n, a, r, g, b) {
    let gp = std.xgui.gp_get(win);
    std.xgui.gp_poly_fill(gp, xs, ys, n, a, r, g, b);
    std.xgui.gp_put(win, gp)
}

// 文字（可指定对齐）：align 0=左 1=中 2=右（水平+垂直），-1 默认
fn gdip_text_align(win, s, x, y, w, h, size, r, g, b, align) {
    let gp = std.xgui.gp_get(win);
    std.xgui.gp_text(gp, s, x, y, w, h, size, r, g, b, align);
    std.xgui.gp_put(win, gp)
}

// 文字：s 文本，(x,y,w,h) 为排版矩形，size 像素字号，微软雅黑
fn gdip_text(win, s, x, y, w, h, size, r, g, b) {
    let fam_slot = nat_alloc(8);
    dl_callf("iii", std.xgui._gp("GdipCreateFontFamilyFromName"), [dl_wstr("微软雅黑"), 0, fam_slot]);
    let fam = nat_get_i64(fam_slot, 0);
    let fnt_slot = nat_alloc(8);
    dl_callf("ifiii", std.xgui._gp("GdipCreateFont"), [fam, size, 0, 2, fnt_slot]);   // style=Regular, UnitPixel=2
    let fnt = nat_get_i64(fnt_slot, 0);
    let brush = std.xgui._gp_fillbrush(std.xgui._gp_rgb(r, g, b));
    let rc = nat_alloc(16);
    nat_set_f32(rc, 0, x);
    nat_set_f32(rc, 4, y);
    nat_set_f32(rc, 8, w);
    nat_set_f32(rc, 12, h);
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let gp = std.xgui._gp_graphics(dc);
    dl_callf("iiiiiii", std.xgui._gp("GdipDrawString"), [gp, dl_wstr(s), -1, fnt, rc, 0, brush]);   // length=-1 表零结尾
    dl_callf("i", std.xgui._gp("GdipDeleteBrush"), [brush]);
    dl_callf("i", std.xgui._gp("GdipDeleteFont"), [fnt]);
    dl_callf("i", std.xgui._gp("GdipDeleteFontFamily"), [fam]);
    dl_callf("i", std.xgui._gp("GdipDeleteGraphics"), [gp]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc])
}
