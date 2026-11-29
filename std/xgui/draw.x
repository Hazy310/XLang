// draw.x —— GDI 绘图（gdi32.dll / user32.dll，立即模式：每次取窗口 DC，画完即还）
// 颜色约定：r/g/b 均为 0-255，内部按 r + g*256 + b*65536（COLORREF 0x00BBGGRR）。
// 重绘：主窗口 WM_PAINT 会由运行时投递 {"type":"paint"} 事件，配合 std.xgui.loop(win, redraw)
//       即可在窗口被遮挡/移动/缩放重绘后自动重画（见 event.x）。
//
// 两套用法：
//  1) 便捷式：xxx(win, ...) 每个函数自带 GetDC/ReleaseDC，改动最少。
//  2) 会话式：dc_get(win) 取一次 DC → 可 dc_clip 设裁剪区 → 多个 dc_* 绘制 → dc_put(win, dc)。
//     裁剪区只在同一次会话内有效（DC 归还后失效），故裁剪必须走会话式。
//
// 依赖内置：dl_open/dl_sym/dl_call/nat_alloc/nat_set_i32/dl_wstr；复用 std.xgui.api_sym。

// 内部：取 gdi32 导出函数地址
fn _gdi_sym(name) {
    dl_sym(dl_open("gdi32.dll"), name)
}

// 内部：RGB -> COLORREF（0x00BBGGRR）
fn _gdi_rgb(r, g, b) {
    r + g * 256 + b * 65536
}

// 内部：还窗口 DC
fn _gdi_release(win, dc) {
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc])
}

// 内部：选中实心刷（返回旧刷）
fn _gdi_brush(dc, r, g, b) {
    let br = dl_call(std.xgui._gdi_sym("CreateSolidBrush"), [std.xgui._gdi_rgb(r, g, b)]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, br]);
    br
}

// 内部：选中画笔（style 见 PS_*；返回旧笔）
fn _gdi_pen(dc, r, g, b, width, style) {
    let pn = dl_call(std.xgui._gdi_sym("CreatePen"), [style, width, std.xgui._gdi_rgb(r, g, b)]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, pn]);
    pn
}

// 内部：置空笔（NULL_PEN=8，填充图形去描边）；返回被替换的旧笔
fn _gdi_no_pen(dc) {
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, dl_call(std.xgui._gdi_sym("GetStockObject"), [8])])
}

// 内部：置空刷（NULL_BRUSH/HOLLOW_BRUSH=5，空心图形不填充）；返回被替换的旧刷
fn _gdi_no_brush(dc) {
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, dl_call(std.xgui._gdi_sym("GetStockObject"), [5])])
}

// ===== 会话式：取/还 DC =====

// 取窗口客户区 DC（配合 dc_put 归还；可 dc_clip 设裁剪区）
fn dc_get(win) {
    dl_call(std.xgui.api_sym("GetDC"), [win])
}

// 归还窗口客户区 DC
fn dc_put(win, dc) {
    std.xgui._gdi_release(win, dc)
}

// 设置裁剪区为矩形 (x,y,w,h)：此后的绘制只在该区域内生效（DC 归还后失效）
fn dc_clip(dc, x, y, w, h) {
    let rgn = dl_call(std.xgui._gdi_sym("CreateRectRgn"), [x, y, x + w, y + h]);
    dl_call(std.xgui._gdi_sym("SelectClipRgn"), [dc, rgn]);
    dl_call(std.xgui._gdi_sym("DeleteObject"), [rgn])
}

// 取消裁剪区（恢复整块客户区可画）
fn dc_clip_off(dc) {
    dl_call(std.xgui._gdi_sym("SelectClipRgn"), [dc, 0])
}

// ===== 会话式：在给定 DC 上绘制 =====

// 直线（dc 版）
fn dc_line(dc, x1, y1, x2, y2, r, g, b, width) {
    let op = std.xgui._gdi_pen(dc, r, g, b, width, 0);
    dl_call(std.xgui._gdi_sym("MoveToEx"), [dc, x1, y1, 0]);
    dl_call(std.xgui._gdi_sym("LineTo"), [dc, x2, y2]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, op])
}

// 虚线（dc 版）：style 1=PS_DASH 2=PS_DOT 3=PS_DASHDOT 4=PS_DASHDOTDOT（GDI 要求线宽=1）
fn dc_line_st(dc, x1, y1, x2, y2, r, g, b, width, style) {
    let op = std.xgui._gdi_pen(dc, r, g, b, width, style);
    dl_call(std.xgui._gdi_sym("MoveToEx"), [dc, x1, y1, 0]);
    dl_call(std.xgui._gdi_sym("LineTo"), [dc, x2, y2]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, op])
}

// 空心矩形（dc 版）
fn dc_rect(dc, x, y, w, h, r, g, b, width) {
    let op = std.xgui._gdi_pen(dc, r, g, b, width, 0);
    let ob = std.xgui._gdi_no_brush(dc);
    dl_call(std.xgui._gdi_sym("Rectangle"), [dc, x, y, x + w, y + h]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, ob]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, op])
}

// 填充矩形（dc 版，无描边）
fn dc_rect_fill(dc, x, y, w, h, r, g, b) {
    let ob = std.xgui._gdi_brush(dc, r, g, b);
    let op = std.xgui._gdi_no_pen(dc);
    dl_call(std.xgui._gdi_sym("Rectangle"), [dc, x, y, x + w, y + h]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, op]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, ob])
}

// 圆角矩形（dc 版）：ew/eh 为圆角椭圆宽高；fill=1 填充，否则空心描边
fn dc_round_rect(dc, x, y, w, h, ew, eh, r, g, b, width, fill) {
    if fill == 1 {
        let ob = std.xgui._gdi_brush(dc, r, g, b);
        let op = std.xgui._gdi_no_pen(dc);
        dl_call(std.xgui._gdi_sym("RoundRect"), [dc, x, y, x + w, y + h, ew, eh]);
        dl_call(std.xgui._gdi_sym("SelectObject"), [dc, op]);
        dl_call(std.xgui._gdi_sym("SelectObject"), [dc, ob])
    } else {
        let op = std.xgui._gdi_pen(dc, r, g, b, width, 0);
        let ob = std.xgui._gdi_no_brush(dc);
        dl_call(std.xgui._gdi_sym("RoundRect"), [dc, x, y, x + w, y + h, ew, eh]);
        dl_call(std.xgui._gdi_sym("SelectObject"), [dc, ob]);
        dl_call(std.xgui._gdi_sym("SelectObject"), [dc, op])
    }
}

// 空心椭圆（dc 版）
fn dc_ellipse(dc, x, y, w, h, r, g, b, width) {
    let op = std.xgui._gdi_pen(dc, r, g, b, width, 0);
    let ob = std.xgui._gdi_no_brush(dc);
    dl_call(std.xgui._gdi_sym("Ellipse"), [dc, x, y, x + w, y + h]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, ob]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, op])
}

// 填充椭圆（dc 版，无描边）
fn dc_ellipse_fill(dc, x, y, w, h, r, g, b) {
    let ob = std.xgui._gdi_brush(dc, r, g, b);
    let op = std.xgui._gdi_no_pen(dc);
    dl_call(std.xgui._gdi_sym("Ellipse"), [dc, x, y, x + w, y + h]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, op]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, ob])
}

// 多边形（dc 版）：pts 扁平数组 [x1,y1,x2,y2,...]；fill=1 填充，否则空心描边
fn dc_poly(dc, pts, r, g, b, width, fill) {
    let n = len(pts) / 2;
    if n < 2 {
        return 0;
    }
    let buf = nat_alloc(n * 8);
    let i = 0;
    while i < n {
        nat_set_i32(buf, i * 8, pts[i * 2]);
        nat_set_i32(buf, i * 8 + 4, pts[i * 2 + 1]);
        i = i + 1;
    }
    if fill == 1 {
        let ob = std.xgui._gdi_brush(dc, r, g, b);
        let op = std.xgui._gdi_no_pen(dc);
        dl_call(std.xgui._gdi_sym("Polygon"), [dc, buf, n]);
        dl_call(std.xgui._gdi_sym("SelectObject"), [dc, op]);
        dl_call(std.xgui._gdi_sym("SelectObject"), [dc, ob])
    } else {
        let op = std.xgui._gdi_pen(dc, r, g, b, width, 0);
        let ob = std.xgui._gdi_no_brush(dc);
        dl_call(std.xgui._gdi_sym("Polygon"), [dc, buf, n]);
        dl_call(std.xgui._gdi_sym("SelectObject"), [dc, ob]);
        dl_call(std.xgui._gdi_sym("SelectObject"), [dc, op])
    }
}

// 圆弧（dc 版）：外接矩形 (x,y,w,h)，起止点 (xr1,yr1)/(xr2,yr2) 决定起止角外接点
fn dc_arc(dc, x, y, w, h, xr1, yr1, xr2, yr2, r, g, b, width) {
    let op = std.xgui._gdi_pen(dc, r, g, b, width, 0);
    let ob = std.xgui._gdi_no_brush(dc);
    dl_call(std.xgui._gdi_sym("Arc"), [dc, x, y, x + w, y + h, xr1, yr1, xr2, yr2]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, ob]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, op])
}

// 单像素点（dc 版）
fn dc_pixel(dc, x, y, r, g, b) {
    dl_call(std.xgui._gdi_sym("SetPixel"), [dc, x, y, std.xgui._gdi_rgb(r, g, b)])
}

// 文字（dc 版）：(x,y,w,h) 排版矩形；flags 见 DT_*（如 1=DT_CENTER 4=DT_VCENTER 32=DT_SINGLELINE
//   16=DT_WORDBREAK）；font 字体名，size 像素高，bold/italic 为 0/1
fn dc_text(dc, s, x, y, w, h, size, r, g, b, flags, font, bold, italic) {
    let weight = 400;
    if bold == 1 {
        weight = 700;
    }
    // CreateFontW(-height,0,0,0,weight,italic,underline0,strike0,charset1,0,0,0,0,face)
    let hf = dl_call(std.xgui._gdi_sym("CreateFontW"),
        [0 - size, 0, 0, 0, weight, italic, 0, 0, 1, 0, 0, 0, 0, dl_wstr(font)]);
    let of = dl_call(std.xgui._gdi_sym("SelectObject"), [dc, hf]);
    dl_call(std.xgui._gdi_sym("SetBkMode"), [dc, 1]);                 // TRANSPARENT=1
    dl_call(std.xgui._gdi_sym("SetTextColor"), [dc, std.xgui._gdi_rgb(r, g, b)]);
    let rc = nat_alloc(16);
    nat_set_i32(rc, 0, x);
    nat_set_i32(rc, 4, y);
    nat_set_i32(rc, 8, x + w);
    nat_set_i32(rc, 12, y + h);
    dl_call(std.xgui.api_sym("DrawTextW"), [dc, dl_wstr(s), -1, rc, flags]);
    dl_call(std.xgui._gdi_sym("SelectObject"), [dc, of]);
    dl_call(std.xgui._gdi_sym("DeleteObject"), [hf])
}

// ===== 便捷式：自带 DC =====

// 直线
fn pen_line(win, x1, y1, x2, y2, r, g, b, width) {
    let dc = std.xgui.dc_get(win);
    std.xgui.dc_line(dc, x1, y1, x2, y2, r, g, b, width);
    std.xgui.dc_put(win, dc)
}

// 虚线：style 1=PS_DASH 2=PS_DOT 3=PS_DASHDOT 4=PS_DASHDOTDOT（GDI 要求线宽=1）
fn pen_line_st(win, x1, y1, x2, y2, r, g, b, width, style) {
    let dc = std.xgui.dc_get(win);
    std.xgui.dc_line_st(dc, x1, y1, x2, y2, r, g, b, width, style);
    std.xgui.dc_put(win, dc)
}

// 空心矩形
fn frame_rect(win, x, y, w, h, r, g, b, width) {
    let dc = std.xgui.dc_get(win);
    std.xgui.dc_rect(dc, x, y, w, h, r, g, b, width);
    std.xgui.dc_put(win, dc)
}

// 填充矩形（无描边）
fn brush_rect(win, x, y, w, h, r, g, b) {
    let dc = std.xgui.dc_get(win);
    std.xgui.dc_rect_fill(dc, x, y, w, h, r, g, b);
    std.xgui.dc_put(win, dc)
}

// 圆角矩形：ew/eh 圆角椭圆宽高；fill=1 填充，否则空心描边
fn round_rect(win, x, y, w, h, ew, eh, r, g, b, width, fill) {
    let dc = std.xgui.dc_get(win);
    std.xgui.dc_round_rect(dc, x, y, w, h, ew, eh, r, g, b, width, fill);
    std.xgui.dc_put(win, dc)
}

// 空心椭圆
fn frame_ellipse(win, x, y, w, h, r, g, b, width) {
    let dc = std.xgui.dc_get(win);
    std.xgui.dc_ellipse(dc, x, y, w, h, r, g, b, width);
    std.xgui.dc_put(win, dc)
}

// 填充椭圆（无描边）
fn brush_ellipse(win, x, y, w, h, r, g, b) {
    let dc = std.xgui.dc_get(win);
    std.xgui.dc_ellipse_fill(dc, x, y, w, h, r, g, b);
    std.xgui.dc_put(win, dc)
}

// 多边形：pts 扁平数组 [x1,y1,x2,y2,...]；fill=1 填充，否则空心描边
fn poly_shape(win, pts, r, g, b, width, fill) {
    let dc = std.xgui.dc_get(win);
    std.xgui.dc_poly(dc, pts, r, g, b, width, fill);
    std.xgui.dc_put(win, dc)
}

// 圆弧：外接矩形 (x,y,w,h)，起止点 (xr1,yr1)/(xr2,yr2) 决定起止角外接点
fn pen_arc(win, x, y, w, h, xr1, yr1, xr2, yr2, r, g, b, width) {
    let dc = std.xgui.dc_get(win);
    std.xgui.dc_arc(dc, x, y, w, h, xr1, yr1, xr2, yr2, r, g, b, width);
    std.xgui.dc_put(win, dc)
}

// 单像素点
fn pixel(win, x, y, r, g, b) {
    let dc = std.xgui.dc_get(win);
    std.xgui.dc_pixel(dc, x, y, r, g, b);
    std.xgui.dc_put(win, dc)
}

// 文字：(x,y) 为左上角，按内容自适应；size 像素高，微软雅黑，透明背景
fn text_out(win, s, x, y, size, r, g, b) {
    let dc = std.xgui.dc_get(win);
    std.xgui.dc_text(dc, s, x, y, 1000, size + 6, size, r, g, b, 32, "微软雅黑", 0, 0);
    std.xgui.dc_put(win, dc)
}

// 文字（增强）：(x,y,w,h) 排版矩形；flags 见 DT_*（1=居中 4=垂直居中 32=单行 16=自动换行
//   2=右对齐 256=不裁剪）；可指定字体/字号/粗体/斜体
fn text_out_ex(win, s, x, y, w, h, size, r, g, b, flags, font, bold, italic) {
    let dc = std.xgui.dc_get(win);
    std.xgui.dc_text(dc, s, x, y, w, h, size, r, g, b, flags, font, bold, italic);
    std.xgui.dc_put(win, dc)
}

// 用纯色清空整个客户区
fn clear_win(win, r, g, b) {
    let dc = std.xgui.dc_get(win);
    let rc = nat_alloc(16);
    dl_call(std.xgui.api_sym("GetClientRect"), [win, rc]);
    let br = dl_call(std.xgui._gdi_sym("CreateSolidBrush"), [std.xgui._gdi_rgb(r, g, b)]);
    dl_call(std.xgui.api_sym("FillRect"), [dc, rc, br]);
    dl_call(std.xgui._gdi_sym("DeleteObject"), [br]);
    std.xgui.dc_put(win, dc)
}
