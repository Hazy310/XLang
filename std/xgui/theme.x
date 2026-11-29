// theme.x —— 视觉样式/主题（uxtheme.dll）
// 用途：开启/关闭控件与窗口的 Windows 视觉样式（Aero/经典），并按主题绘制背景与文字。
// SetWindowTheme 一般需在创建控件前调用才完全生效（已创建的控件可能需要重建才切换样式）。
// 主题类名（cls）常用："WINDOW" / "BUTTON" / "EDIT" / "COMBOBOX" / "SCROLLBAR" / "PROGRESS" 等；
// part/state 为各部件的编号与状态号（见 Windows 主题文档，如 BUTTON 的 BP_PUSHBUTTON=1、PBS_NORMAL=1）。
// 依赖内置：dl_open/dl_sym/dl_call/nat_alloc/nat_set_i32/nat_get_i32/dl_wstr；复用 std.xgui.api_sym。

// 内部：取 uxtheme 导出函数地址
fn _ux(sym) {
    dl_sym(dl_open("uxtheme.dll"), sym)
}

// 系统是否启用了视觉样式（返回 0/1）
fn theme_active() {
    dl_call(std.xgui._ux("IsThemeActive"), [])
}

// 当前进程是否启用视觉样式（返回 0/1）
fn theme_app() {
    dl_call(std.xgui._ux("IsAppThemed"), [])
}

// 为窗口/控件启用指定主题（app 为子应用名，如 "Explorer"）
fn theme_set(win, app) {
    dl_call(std.xgui._ux("SetWindowTheme"), [win, dl_wstr(app), dl_wstr("")])
}

// 关闭窗口/控件的视觉样式，回到经典外观
fn theme_classic(win) {
    dl_call(std.xgui._ux("SetWindowTheme"), [win, dl_wstr(""), dl_wstr("")])
}

// 打开主题数据，返回 HTHEME 句柄（0 失败）；cls 为类名如 "BUTTON"
fn theme_open(win, cls) {
    dl_call(std.xgui._ux("OpenThemeData"), [win, dl_wstr(cls)])
}

// 关闭主题句柄
fn theme_close(ht) {
    dl_call(std.xgui._ux("CloseThemeData"), [ht])
}

// 判断某部件/状态是否被当前主题定义（返回 0/1）
fn theme_part(ht, part, st) {
    dl_call(std.xgui._ux("IsThemePartDefined"), [ht, part, st])
}

// 按主题绘制背景到窗口客户区 (x,y,w,h)
fn theme_bg(ht, win, part, st, x, y, w, h) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let rc = nat_alloc(16);
    nat_set_i32(rc, 0, x);
    nat_set_i32(rc, 4, y);
    nat_set_i32(rc, 8, x + w);
    nat_set_i32(rc, 12, y + h);
    dl_call(std.xgui._ux("DrawThemeBackground"), [ht, dc, part, st, rc, 0]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc])
}

// 按主题绘制文字到窗口客户区 (x,y,w,h)；flags 默认 32（DT_SINGLELINE）
fn theme_text_draw(ht, win, part, st, s, x, y, w, h, flags) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let rc = nat_alloc(16);
    nat_set_i32(rc, 0, x);
    nat_set_i32(rc, 4, y);
    nat_set_i32(rc, 8, x + w);
    nat_set_i32(rc, 12, y + h);
    dl_call(std.xgui._ux("DrawThemeText"), [ht, dc, part, st, dl_wstr(s), -1, flags, 0, rc]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc])
}

// 取主题颜色（prop 为 TMT_* 属性号，如 TMT_TEXTCOLOR=3803），返回 COLORREF（0x00BBGGRR）
fn theme_color(ht, part, st, prop) {
    let out = nat_alloc(4);
    dl_call(std.xgui._ux("GetThemeColor"), [ht, part, st, prop, out]);
    nat_get_i32(out, 0)
}

// ===== 扩充：属性查询 =====

// 取整型属性（如 TMT_ALPHALEVEL=204、TMT_BORDERSIZE=2403）
fn theme_int(ht, part, st, prop) {
    let out = nat_alloc(4);
    dl_call(std.xgui._ux("GetThemeInt"), [ht, part, st, prop, out]);
    nat_get_i32(out, 0)
}

// 取布尔属性（如 TMT_FLATMENUS=1001），返回 0/1
fn theme_bool(ht, part, st, prop) {
    let out = nat_alloc(4);
    dl_call(std.xgui._ux("GetThemeBool"), [ht, part, st, prop, out]);
    nat_get_i32(out, 0)
}

// 取枚举属性（如 TMT_IMAGELAYOUT=401），返回枚举值
fn theme_enum(ht, part, st, prop) {
    let out = nat_alloc(4);
    dl_call(std.xgui._ux("GetThemeEnumValue"), [ht, part, st, prop, out]);
    nat_get_i32(out, 0)
}

// 取字符串属性，失败返回 ""
fn theme_string(ht, part, st, prop) {
    let out = nat_alloc(1024);
    let hr = dl_call(std.xgui._ux("GetThemeString"), [ht, part, st, prop, out, 512]);
    if hr != 0 {
        return "";
    }
    dl_wcstr(out)
}

// 取部件推荐尺寸：ts 0=TS_MIN 1=TS_TRUE 2=TS_DRAW；返回原生缓冲（读 nat_get_i32(buf,0)=宽 4=高）
fn theme_size(win, ht, part, st, ts) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let out = nat_alloc(8);
    dl_call(std.xgui._ux("GetThemePartSize"), [ht, dc, part, st, 0, ts, out]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc]);
    out
}

// 取部件边距（prop 如 TMT_CONTENTMARGINS=3602）；返回原生缓冲（读 0/4/8/12 = 左/右/上/下）
fn theme_margins(win, ht, part, st, prop) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let out = nat_alloc(16);
    dl_call(std.xgui._ux("GetThemeMargins"), [ht, dc, part, st, prop, 0, out]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc]);
    out
}

// 取主题字体名（prop 如 TMT_FONT=210），失败返回 ""
fn theme_font_name(win, ht, part, st, prop) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let out = nat_alloc(96);                 // LOGFONTW，lfFaceName 偏移 28
    let hr = dl_call(std.xgui._ux("GetThemeFont"), [ht, dc, part, st, prop, out]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc]);
    if hr != 0 {
        return "";
    }
    dl_wcstr(out + 28)
}

// 取主题字体大小（LOGFONTW.lfHeight，负数表示字符高度）
fn theme_font_height(win, ht, part, st, prop) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let out = nat_alloc(96);
    dl_call(std.xgui._ux("GetThemeFont"), [ht, dc, part, st, prop, out]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc]);
    nat_get_i32(out, 0)
}

// 按主题字体直接绘制文字到窗口 (x,y,w,h)：字体名/大小取自主题，颜色取自主题文字色
fn theme_text_draw_font(win, ht, part, st, s, x, y, w, h, flags) {
    let font = std.xgui.theme_font_name(win, ht, part, st, 210);
    let size = 0 - std.xgui.theme_font_height(win, ht, part, st, 210);
    if font == "" {
        font = "微软雅黑";
    }
    if size <= 0 {
        size = 12;
    }
    let col = std.xgui.theme_color(ht, part, st, 3803);
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    std.xgui.dc_text(dc, s, x, y, w, h, size, col % 256, col / 256 % 256, col / 65536 % 256,
        flags, font, 0, 0);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc])
}

// 取主题文字排版范围（返回原生缓冲，读 0/4/8/12 = left/top/right/bottom）
fn theme_text_extent(win, ht, part, st, s, flags) {
    let dc = dl_call(std.xgui.api_sym("GetDC"), [win]);
    let out = nat_alloc(16);
    dl_call(std.xgui._ux("GetThemeTextExtent"),
        [ht, dc, part, st, dl_wstr(s), -1, flags, 0, out]);
    dl_call(std.xgui.api_sym("ReleaseDC"), [win, dc]);
    out
}

// ===== 扩充：系统属性 =====

// 主题系统颜色（idx 为 COLOR_* ，如 COLOR_WINDOW=5），返回 COLORREF
fn theme_sys_color(ht, idx) {
    dl_call(std.xgui._ux("GetThemeSysColor"), [ht, idx])
}

// 主题系统尺寸（idx 为 SM_* ，如 SM_CXVSCROLL=2）
fn theme_sys_size(ht, idx) {
    dl_call(std.xgui._ux("GetThemeSysSize"), [ht, idx])
}

// 设置本进程启用的主题部件（mask：1=非客户区 2=控件 4=客户区；三者全开传 7）
fn theme_app_props(mask) {
    dl_call(std.xgui._ux("SetThemeAppProperties"), [mask])
}
