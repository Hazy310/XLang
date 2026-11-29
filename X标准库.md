# XLang 标准库参考

标准库位于 `xlang.exe` 同级目录 `std/`。顶层 `.x` 文件与子目录模块均可通过 `import std.xxx` 导入。

## 导入方式

```XLang
import std.math;         // 目录模块
import std.math.trig;    // 单文件模块
import std.json;         // 顶层文件模块
import std.*;            // 全部顶层模块
```

导入后以 `std.模块.函数`（或 `模块.函数` 无前缀别名、`::`）调用。

> **模块缓存**：导入的模块会编译缓存到 `xlang.exe` 同目录 `.xmodcache/`；改动 `std/` 下任何文件后需删除该缓存目录才会生效。

---

# 一、顶层模块

## std.math（已并入目录，见 math/ 章节）

早期 `abs/pow/sqrt/...` 为顶层 `std.math`，现统一收进 `std/math/` 目录模块。

## std.re —— 正则 / 字符串匹配（字符安全，支持中文）

| 函数 | 说明 |
|---|---|
| `split(str, sep)` | 按分隔符拆成数组 |
| `contains(str, sub)` | 是否包含子串 |
| `replace(str, old, new)` | 全部替换 |
| `replace_first(str, old, new)` | 替换首个 |

```XLang
import std.re;
print(std.re.split("a,b,c", ","));          // [a, b, c]
print(std.re.replace("hello hi", "h", "x")); // xello xi
```

## std.bigint —— 大整数（超出 i64 范围）

| 函数 | 说明 |
|---|---|
| `parse(str)` | 解析字符串为大整数 |
| `to_string(bi)` | 转字符串 |
| `from_int(n)` | 从整数创建 |
| `cmp(a,b)` `eq/gt/lt/ge/le/ne(a,b)` | 比较 |
| `is_zero(bi)` | 是否为零 |
| `add(a,b)` `sub(a,b)` `mul(a,b)` `div(a,b)` `mod(a,b)` | 四则 |
| `mul_digit(a,n)` | 乘一位数 |
| `divmod(a,b)` | 商和余数 |
| `pow(a,b)` | 幂 |
| `fact(n)` | 阶乘 |
| `gcd(a,b)` | 最大公约数 |

```XLang
import std.bigint;
let a = std.bigint.parse("100000000000000000000");
let b = std.bigint.parse("99999999999999999999");
print(std.bigint.add(a, b));
```

## std.json —— JSON 解析与序列化

| 函数 | 说明 |
|---|---|
| `parse(str)` | JSON 字符串 -> XLang 值（dict/数组/数字/字符串/布尔/null） |
| `stringify(v)` | XLang 值 -> JSON 字符串 |
| `escape(s)` | 转义字符串 |
| `stringify_arr(a)` / `stringify_dict(d)` | 分别序列化数组/字典 |

```XLang
import std.json;
let d = std.json.parse('{"name":"Tom","age":18}');
print(d["name"]);                 // Tom
print(std.json.stringify(d));     // {"name":"Tom","age":18}
```

支持 `\uXXXX` Unicode 转义。

## std.argparse —— 命令行参数解析

| 函数 | 说明 |
|---|---|
| `parse(args)` | 解析参数数组 -> 选项字典 |
| `has(d, key)` | 是否含某选项 |
| `get(d, key)` | 取选项值 |

## std.csv —— CSV 读写

| 函数 | 说明 |
|---|---|
| `parse(text)` | 解析 CSV 文本 -> 二维数组 |
| `read(path)` | 读 CSV 文件 |
| `write(rows)` | 序列化为 CSV 字符串 |
| `save(path, rows)` | 写入文件 |
| `esc_field(field)` | 转义字段（含逗号/引号时） |

## std.text —— 字符串工具

| 函数 | 说明 |
|---|---|
| `contains(s, sub)` | 是否包含 |
| `replace(s, old, new)` | 全部替换 |
| `split(s, sep)` | 拆分 |
| `repeat(s, n)` | 重复 n 次 |
| `trim(s)` | 去首尾空白 |
| `count(s, sub)` | 子串出现次数 |
| `reverse(s)` | 反转 |
| `pad_left(s, n, ch)` `pad_right(s, n, ch)` | 补齐 |
| `center(s, n, ch)` | 居中 |
| `truncate(s, n)` | 截断到 n 字符 |

## std.log —— 分级日志 + 写文件

| 函数 | 说明 |
|---|---|
| `set_level(n)` | 设置日志级别 |
| `set_file(path)` | 开启写入日志文件 |
| `reset_file()` | 重置日志文件 |
| `clear_log()` | 清空日志 |
| `close_log()` | 关闭日志文件 |
| `out(level, msg)` | 输出任意级别 |
| `debug(msg)` `info(msg)` `warn(msg)` `error(msg)` | 分级输出 |

## std.stats —— 统计

| 函数 | 说明 |
|---|---|
| `sort(a)` `sum(a)` `mean(a)` `min(a)` `max(a)` `range(a)` | 基础 |
| `median(a)` `mode(a)` | 中位数/众数 |
| `variance(a)` `stddev(a)` `sqrt(x)` | 方差/标准差 |
| `percentile(a, p)` | 百分位 |

## std.finance —— 金融计算

| 函数 | 说明 |
|---|---|
| `simple_interest(p, r, t)` | 单利 |
| `compound(p, r, n, t)` | 复利 |
| `fv(pv, r, n)` `pv(fv, r, n)` | 终值/现值 |
| `pmt(loan, r, n)` | 等额还款 |
| `total_repay(loan, r, n)` | 总还款额 |
| `annuity_fv(pmt, r, n)` | 年金终值 |

## std.datetime —— 日期时间

| 函数 | 说明 |
|---|---|
| `is_leap(y)` `days_in_month(y,m)` `is_valid(y,m,d)` | 日期校验 |
| `day_of_week(y,m,d)` `day_of_year(y,m,d)` | 星期/年内天数 |
| `add_days(y,m,d,n)` `add_months` `add_years` | 加减 |
| `days_between(...)` | 天数差 |
| `to_timestamp(y,m,d,h,mi,s)` `from_timestamp(ts)` | 时间戳互转 |
| `now()` | 当前时间 |
| `strftime(fmt, ...)` | 格式化 |
| `month_name(m)` `month_abbr(m)` | 月份名 |
| `weekday_name(d)` `weekday_abbr(d)` | 星期名 |

## std.path —— 路径工具

| 函数 | 说明 |
|---|---|
| `norm(p)` | 规范化 |
| `join(a, b)` | 拼接 |
| `basename(p)` | 文件名 |
| `dirname(p)` | 目录名 |
| `ext(p)` | 扩展名 |

```XLang
import std.path;
print(std.path.join("a", "b"));   // a\b（Windows）
```

## std.gui —— 对话框（MessageBoxW）

| 函数 | 说明 |
|---|---|
| `msg(title, text)` | 普通消息框 |
| `info(title, text)` | 信息框 |
| `warn(title, text)` | 警告框 |
| `error(title, text)` | 错误框 |
| `confirm(title, text)` | 确认框，返回 true/false |
| `ask(title, text)` | 询问框，返回 true/false |

```XLang
import std.gui;
std.gui.info("提示", "中文无乱码");
```

## std.guix —— 真窗口 GUI 控件库（Win32）

| 函数 | 说明 |
|---|---|
| `window(title, w, h)` | 创建主窗口，返回句柄 |
| `show(hwnd)` | 显示窗口 |
| `next(hwnd)` | 取事件 dict{type,ctrl} |
| `button(parent, id, text, x, y, w, h)` | 按钮 |
| `label(parent, id, text, x, y, w, h)` | 文本标签 |
| `edit(parent, id, text, x, y, w, h)` | 输入框 |
| `set_text(ctrl, text)` | 设文本 |
| `get_text(ctrl)` | 取文本 |
| `set_font(ctrl, size, name)` | 改字体 |
| `move_ctrl(ctrl, x, y, w, h)` | 移动/缩放 |
| `focus(ctrl)` | 聚焦 |
| `enable(ctrl, on)` | 启用/禁用 |
| `icon(hwnd, path)` | 设置图标 |
| `bg_color(hwnd, r, g, b)` | 背景色 |
| `close(hwnd)` | 关闭窗口 |

```XLang
import std.guix;
let w = std.guix.window("示例", 300, 200);
let b = std.guix.button(w, 1, "点我", 20, 50, 100, 40);
std.guix.show(w);
let running = true;
while running {
    let ev = std.guix.next(w);
    if ev["type"] == "close" { running = false; }
}
std.guix.close(w);
```

> **std.guix 与 std.xgui**：`std.guix` 是早期控件库（窗口 + 按钮 / 标签 / 输入框基础控件）；`std.xgui` 是更完整的新版控件库（详见下节），推荐新项目使用 `std.xgui`。

## std.xgui —— 真窗口控件库（完整版）

导入 `import std.xgui;`（目录模块，统一以 `std.xgui.函数` 调用）。底层同样基于 Win32 预定义类（BUTTON / STATIC / EDIT 等）与 `dl_*`。

### 窗口与事件（core.x / win.x / event.x）

| 函数 | 说明 |
|---|---|
| `window(title, w, h)` | 创建主窗口，返回句柄 |
| `show(hwnd)` / `hide(hwnd)` | 显示 / 隐藏窗口 |
| `next(hwnd)` | 取下一事件 `{type:"close"/"click", ctrl:id}` |
| `close(hwnd)` | 同步销毁窗口（**勿在事件循环中调用**） |
| `quit(hwnd)` | 异步关窗（PostMessage WM_CLOSE，事件循环内安全关窗） |
| `run(hwnd)` | 泵事件直到窗口关闭（忽略点击） |
| `flush(hwnd)` | 清空待处理事件队列 |
| `move_ctrl(ctrl, x, y, w, h)` | 移动 / 缩放控件或窗口 |
| `focus(ctrl)` | 聚焦 |
| `enable(ctrl, on)` | 启用 / 禁用 |
| `set_title(win, str)` | 设置标题 |
| `resize(win, x, y, w, h)` | 缩放窗口 |
| `maximize(win)` / `minimize(win)` / `restore(win)` | 最大化 / 最小化 / 还原 |
| `bring_to_front(win)` | 置前 |
| `set_topmost(win, on)` | 置顶开关 |
| `screen_size()` | 屏幕尺寸 `[宽, 高]` |
| `icon(win, path)` | 设置图标（.ico） |
| `bg_color(win, r, g, b)` | 背景色 |

### 控件创建（widgets.x）

| 函数 | 说明 |
|---|---|
| `button(parent, id, text, x, y, w, h)` | 按钮 |
| `label(parent, id, text, x, y, w, h)` | 标签（STATIC） |
| `edit(parent, id, text, x, y, w, h)` | 单行输入框 |
| `edit_ml(...)` | 多行输入框 |
| `edit_password(...)` | 密码框 |
| `edit_readonly(...)` / `set_readonly(ctrl, on)` | 只读输入框 |
| `checkbox(...)` / `check_get(ctrl)` / `check_set(ctrl, on)` | 复选框 |
| `radio(...)` | 单选按钮（同组互斥） |
| `groupbox(...)` | 分组框 |
| `combobox(parent, id, x, y, w, h)` / `listbox(...)` | 下拉框 / 列表框 |
| `progressbar(...)` / `progress_set(ctrl, pos, max)` | 进度条 |
| `slider(..., min, max, ...)` / `slider_get(ctrl)` / `slider_set(ctrl, pos)` | 滑块 |
| `bitmap(parent, id, path, x, y, w, h)` | 位图（.bmp/.ico） |

### 文本与字体（text.x）

| 函数 | 说明 |
|---|---|
| `get_text(ctrl)` | 读文本（按实际长度分配，无 256 截断） |
| `get_text_len(ctrl)` | 文本长度 |
| `set_text(ctrl, text)` | 设文本 |
| `set_font(ctrl, size, name)` | 设字体（如 `name="微软雅黑"`） |

### 下拉框 / 列表框条目（lists.x）

| 函数 | 说明 |
|---|---|
| `combo_add(ctrl, s)` / `combo_sel(ctrl)` / `combo_set(ctrl, idx)` / `combo_text(ctrl, idx)` / `combo_count(ctrl)` / `combo_clear(ctrl)` | 下拉框 |
| `list_add(ctrl, s)` / `list_sel(ctrl)` / `list_text(ctrl, idx)` / `list_count(ctrl)` / `list_del(ctrl, idx)` / `list_clear(ctrl)` | 列表框 |

### 菜单（menu.x）

| 函数 | 说明 |
|---|---|
| `menu(parent, items)` | 创建菜单栏。`items` 形如 `[["文件", ["新建", "打开", "-", "退出"]], ...]`，`"-"` 为分隔符 |

菜单项 ID 规则：`(顶层序号+1)*10 + 子项序号`；点击经 `ev["type"]=="click"`、`ev["ctrl"]` 为该项 ID。

### 对话框（dialog.x）

| 函数 | 说明 |
|---|---|
| `msgbox(parent, title, text, flags)` | 消息框（flags：0 确定 / 4 是否 / 32 问号 / 48 感叹 / 16 错误；返回 1 / 6 / 7） |
| `inputbox(parent, title, prompt, default)` | 输入框（取消返回空串） |
| `open_file(title, filter)` | 打开文件对话框（filter 形如 `"文本\|*.txt\|全部\|*.*"`） |
| `save_file(title, filter)` | 保存文件对话框 |
| `pick_color()` | 取色，确定返回 `[r,g,b]`，取消返回空串 |

```XLang
import std.xgui;
let w = std.xgui.window("示例", 400, 300);
let b = std.xgui.button(w, 1, "点我", 20, 100, 100, 40);
let lb = std.xgui.label(w, 2, "就绪", 20, 40, 200, 24);
let cb = std.xgui.checkbox(w, 3, "选项", 20, 70, 100, 24);
std.xgui.show(w);
let running = true;
while running {
    let ev = std.xgui.next(w);
    if ev["type"] == "close" { running = false; }
    if ev["type"] == "click" and ev["ctrl"] == 1 {
        std.xgui.set_text(lb, "已点击 " + std.xgui.check_get(cb));
    }
}
std.xgui.quit(w);   // 事件循环内关窗请用 quit，勿用 close
```

### draw.x —— GDI 绘图（立即模式）

颜色 r/g/b 均为 0-255。两套用法：**便捷式** `xxx(win, ...)`（每次自带 GetDC/ReleaseDC）与**会话式** `dc_get(win)` → `dc_*` 绘制 → `dc_put(win, dc)`（裁剪区只在会话式内有效）。主窗口 WM_PAINT 会投递 `{"type":"paint"}` 事件，配合 `loop(win, redraw)` 自动重放绘制。

| 便捷式 | 会话式 | 说明 |
|---|---|---|
| `pen_line(win, x1,y1,x2,y2, r,g,b, width)` | `dc_line(dc, ...)` | 直线 |
| `pen_line_st(..., style)` | `dc_line_st(...)` | 虚线：1=虚线 2=点线 3=点划线 4=双点划线（线宽须 1） |
| `frame_rect(win, x,y,w,h, r,g,b, width)` | `dc_rect(...)` | 空心矩形 |
| `brush_rect(win, x,y,w,h, r,g,b)` | `dc_rect_fill(...)` | 填充矩形（无描边） |
| `round_rect(win, ..., ew,eh, fill)` | `dc_round_rect(...)` | 圆角矩形（fill=1 填充） |
| `frame_ellipse(...)` | `dc_ellipse(...)` | 空心椭圆 |
| `brush_ellipse(...)` | `dc_ellipse_fill(...)` | 填充椭圆 |
| `poly_shape(win, pts, ..., fill)` | `dc_poly(...)` | 多边形，pts 扁平数组 `[x1,y1,x2,y2,...]` |
| `pen_arc(win, ..., xr1,yr1,xr2,yr2, ...)` | `dc_arc(...)` | 圆弧 |
| `pixel(win, x, y, r,g,b)` | `dc_pixel(...)` | 单像素点 |
| `text_out(win, s, x, y, size, r,g,b)` | `dc_text(...)` | 文字（便捷式微软雅黑、透明背景） |
| `text_out_ex(win, ..., flags, font, bold, italic)` | — | 文字增强：flags 1=居中 4=垂直居中 16=换行 32=单行 2=右对齐 |
| `clear_win(win, r,g,b)` | — | 纯色清空整个客户区 |

会话式辅助：`dc_get(win)` / `dc_put(win, dc)` / `dc_clip(dc, x,y,w,h)`（设裁剪区）/ `dc_clip_off(dc)`。

```XLang
import std.xgui;
let w = std.xgui.window("画图", 300, 200);
std.xgui.show(w);
std.xgui.brush_rect(w, 10, 10, 80, 40, 30, 144, 255);
std.xgui.text_out(w, "你好 GDI", 10, 60, 16, 255, 255, 255);
```

### gdip.x —— GDI+ 绘图（抗锯齿 / 渐变 / 曲线 / 半透明 / 图片）

使用前先 `gdip_init()`（返回 token，退出时 `gdip_end(token)`）。颜色 r/g/b 0-255；REAL 浮点参数走 `dl_callf`。同样分**便捷式**（`gdip_xxx(win, ...)`）与**会话式**（`gp_get(win)` → `gp_*` → `gp_put(win, gp)`，半透明叠加等需同一 graphics 内连续调用时用）。

| 函数 | 说明 |
|---|---|
| `gdip_line / gdip_rect / gdip_rect_fill / gdip_ellipse / gdip_ellipse_fill` | 基础图元（便捷式） |
| `gdip_arc(win, ..., start, sweep, ...)` | 圆弧（角度制，可浮点） |
| `gdip_rect_grad(win, x,y,w,h, r1,g1,b1, r2,g2,b2)` | 线性渐变填充（顶色→底色） |
| `gdip_clear(win, r,g,b)` | 纯色清空 |
| `gdip_line_dash(..., dash)` / `gdip_curve(...)` / `gdip_bezier(...)` | 虚线 / 平滑曲线（tension 0.5 常用）/ 三次贝塞尔 |
| `gdip_rect_fill_a / gdip_ellipse_fill_a / gdip_poly_fill` | 半透明填充（a 0-255） |
| `gdip_text / gdip_text_align(win, s, x,y,w,h, size, r,g,b, align)` | 文字（align 0=左 1=中 2=右，-1 默认） |
| `gp_*`（gp_line/gp_rect/gp_ellipse/gp_arc/gp_curve/gp_bezier/gp_text/gp_clip...） | 会话式对应版本；`gp_clip(gp,x,y,w,h)` 裁剪、`gp_clip_off` 取消 |
| `gdip_image_load(path)` / `gdip_image_free(img)` / `gdip_image_w/h(img)` | 图片加载/释放/尺寸 |
| `gdip_image(win, path, x, y)` / `gdip_image_rect(win, path, x,y,w,h)` | 便捷画图（原始 / 缩放尺寸） |

```XLang
import std.xgui;
let token = std.xgui.gdip_init();
let w = std.xgui.window("GDI+", 300, 200);
std.xgui.show(w);
std.xgui.gdip_rect_grad(w, 10, 10, 200, 100, 30, 144, 255, 255, 255, 255);
std.xgui.gdip_rect_fill_a(w, 50, 50, 100, 80, 128, 255, 0, 0);   // 半透明红
std.xgui.gdip_end(token);
```

### theme.x —— 视觉样式 / 主题（uxtheme.dll）

| 函数 | 说明 |
|---|---|
| `theme_active()` / `theme_app()` | 系统/本进程是否启用视觉样式（0/1） |
| `theme_set(win, app)` / `theme_classic(win)` | 启用指定主题 / 回经典外观（一般需在控件创建前调用） |
| `theme_open(win, cls)` / `theme_close(ht)` | 打开/关闭主题句柄（cls 如 "BUTTON" / "WINDOW"） |
| `theme_bg(ht, win, part, st, x,y,w,h)` | 按主题绘制背景 |
| `theme_text_draw(...)` / `theme_text_draw_font(...)` | 按主题绘制文字（后者字体/颜色直接取自主题） |
| `theme_color(ht, part, st, prop)` | 取主题颜色（prop 如 TMT_TEXTCOLOR=3803），返回 COLORREF |
| `theme_int / theme_bool / theme_enum / theme_string` | 取整型/布尔/枚举/字符串属性 |
| `theme_size / theme_margins / theme_text_extent` | 取部件推荐尺寸/边距/文字排版范围（返回原生缓冲，`nat_get_i32` 读取） |
| `theme_font_name / theme_font_height` | 取主题字体名/字号 |
| `theme_sys_color(ht, idx)` / `theme_sys_size(ht, idx)` | 主题系统颜色/尺寸 |
| `theme_app_props(mask)` | 设置本进程主题部件（1=非客户区 2=控件 4=客户区，全开 7） |

## std.num —— 数值工具

导入 `import std.num;`，自包含实现（不依赖 `std.math`）。

| 函数 | 说明 |
|---|---|
| `sign(x)` | 符号函数（1 / -1 / 0） |
| `clamp(x, lo, hi)` | 截断到 `[lo, hi]` |
| `lerp(a, b, t)` | 线性插值（`t` 自动 clamp 到 `[0,1]`） |
| `remap(x, in_lo, in_hi, out_lo, out_hi)` | 区间重映射 |
| `smoothstep(edge0, edge1, x)` | 平滑阶跃（Hermite 插值） |
| `isclose(a, b, eps)` | 近似相等判定 |
| `root(x, n)` | n 次方根（牛顿迭代） |
| `log_base(x, base)` | 任意底对数 |
| `cumsum(a)` | 前缀和 |
| `diff(a)` | 一阶差分 |
| `moving_average(a, k)` | 滑动平均（窗口 k） |
| `normalize(a)` | 向量 L2 归一化 |
| `rms(a)` | 均方根 |
| `percentile_rank(a, x)` | 百分位排名 |
| `l2dist(a, b)` | 两点欧氏距离 |

## std.graph —— 图算法（字典邻接表）

导入 `import std.graph;`。**独立于 `std.data.graph`**：本模块面向「字典邻接表 + 字符串节点」，提供最短路等；`std.data.graph` 面向「纯数组整数索引」，提供拓扑排序 / MST / SCC。

图数据结构（邻接表）：

```XLang
{ "A": {"B": 1, "C": 4}, "B": {"A": 1, "C": 2}, "C": {"A": 4, "B": 2} }
```

| 函数 | 说明 |
|---|---|
| `nodes(graph)` | 所有节点标签数组 |
| `edge_count(graph)` | 边数（有向按单向计） |
| `dijkstra(graph, start)` | Dijkstra 最短路，返回 `{dist, prev}` |
| `shortest_path(graph, start, end)` | 最短路径节点序列（含两端） |
| `bfs(graph, start)` | 广度优先遍历序 |
| `dfs(graph, start)` | 深度优先遍历序 |
| `connected_components(graph)` | 连通分量（无向视角），返回分量标签数组的数组 |
| `reachable(graph, start, end)` | 可达性判定（1/0） |
| `reverse_graph(graph)` | 反转有向图（保留权值） |
| `in_degree(graph)` | 入度表（无向图即邻接数） |
| `uniform_grid(rows, cols, w)` | 均匀网格图（四邻接），节点标签 `"r,c"` |

```XLang
import std.graph;
let g = { "A": {"B": 1, "C": 4}, "B": {"A": 1, "C": 2}, "C": {"A": 4, "B": 2} };
print(std.graph.shortest_path(g, "A", "C"));   // [A, B, C]
```

## std.base64 —— Base64 编解码

| 函数 | 说明 |
|---|---|
| `encode(s)` | 标准字母表编码（自动补 `=`） |
| `encode_url(s)` | URL 安全字母表编码（`- _` 替代 `+ /`） |
| `decode(s)` | 解码（自动兼容两种字母表，忽略空白与 `=` 填充） |
| `decode_str(s)` | `decode` 的别名 |

```XLang
import std.base64;
print(std.base64.encode("hello"));   // aGVsbG8=
```

## std.xml —— XML 解析与查询

| 函数 | 说明 |
|---|---|
| `parse(text)` | 解析 XML 文本，返回根节点对象 |
| `load_file(file)` | 读取文件并解析 |
| `find(node, tag)` | 查找第一个指定标签的子孙节点，无则返回空字符串 |
| `find_all(node, tag)` | 查找所有指定标签的子孙节点（数组） |
| `attr(node, name)` | 取节点属性值，无则返回空字符串 |
| `text(node)` | 节点及其子孙的累积文本 |
| `escape(s)` / `unescape(s)` | 实体转义 / 还原（支持 `&#NNN;`、`&#xHH;`） |

节点对象结构：`{ "tag": 标签名, "attrs": {...}, "children": [...], "text": "..." }`

## std.toml —— TOML 解析与生成

| 函数 | 说明 |
|---|---|
| `parse(text)` | 解析 TOML 文本 -> 嵌套字典（`[a.b]` -> `root["a"]["b"]`） |
| `load_file(file)` | 读取文件并解析 |
| `stringify(d)` | 嵌套字典 -> TOML 字符串（子字典输出为节） |
| `save(file, d)` | 写入 TOML 文件 |

支持字符串（含转义 / 字面 `'...'`）、整数与浮点（含 `_` 分隔、科学计数法）、布尔、数组、内联表、节头 `[a.b]` 与表数组 `[[a.b]]`。

## std.io —— 终端 IO / 无阻塞键入

| 函数 | 说明 |
|---|---|
| `kbhit()` | 是否有按键等待（1/0），非阻塞 |
| `getch()` | 读一个原始键码（阻塞） |
| `read_key()` | 非阻塞读规范化按键：-1 无键；1=左 2=右 3=上 4=下 5=空格 6=回车 7=Esc 8=q，其余返回原始 ASCII 码 |
| `write(s)` / `writeln(s)` | 输出字符串（不换行 / 换行） |
| `cls()` | 清屏 |
| `sleep_ms(ms)` | 毫秒级休眠（kernel32.Sleep，不占 CPU） |
| `gotoxy(x, y)` | 光标定位（0 起），配合局部重绘避免整屏 cls 闪烁 |
| `read_line(prompt)` | 带提示的行输入 |

方向键 / WASD 均已归一化，适合贪吃蛇、俄罗斯方块等控制台游戏。底层经 `ucrtbase.dll` / `kernel32.dll`（首次调用自动惰性加载）。

```XLang
import std.io;
while true {
    let k = std.io.read_key();
    if k == -1 { std.io.sleep_ms(10); }   // 无键：小睡避免空转
    else if k == 7 { break; }             // Esc 退出
    else { print(k); }
}
```

## std.time —— 高精度计时

| 函数 | 说明 |
|---|---|
| `perf_ms()` | 高精度单调计时，毫秒（Float，QueryPerformanceCounter） |
| `perf_s()` | 同上，单位秒 |
| `tick_ms()` | 系统开机至今毫秒（Int64，GetTickCount64） |
| `sleep_ms(ms)` | 毫秒休眠（与 std.io 同款） |
| `bench(f)` | 执行无参函数 f，返回耗时毫秒（Float），基准测试便捷入口 |

```XLang
import std.time;
let ms = std.time.bench(fn() { let s = 0; for i in 1..1000 { s = s + i; } });
print(ms);
```

> 日期/日历换算见 `std.datetime`（内置 `now()` 已提供 UNIX 微秒时间戳）。

## std.physics —— 轻量 3D 物理

面向体素/高度图世界（长度单位 = 世界格，时间单位 = 帧）。依赖 `std.math`。

| 函数 | 说明 |
|---|---|
| `fall(z, vz, g)` | 重力积分一步，返回 `{z, vz, landed}`；z 钳到 0，落地时 vz 清零、landed=1 |
| `jump_impulse(h, g)` | 想跳 h 格高时的初速度（v0² = 2·g·h） |
| `impact_speed(drop, g)` | 从静止下落 drop 格命中地面的末速度 |
| `move_vec(dir, dist)` | 二维速度分解：dir 弧度 → `[dx, dy]` |
| `walk_slide(floor_fn, x, y, nx, ny, feet_h, max_step)` | 高度图碰撞滑行：目标格台阶超出 max_step 则挡住，整体挡住时单轴滑行（贴墙走），返回实际可达 `[x, y]` |

```XLang
import std.physics;
let st = { "z": 0.0, "vz": 0.0 };
// 每帧：
let r = std.physics.fall(st["z"], st["vz"], 0.5);
st = r;
if st["landed"] == 1 { /* 落地 */ }
```

## std.uuid —— UUID 生成

| 函数 | 说明 |
|---|---|
| `v4()` | 生成随机 UUID v4 |
| `v4_many(n)` | 批量生成 n 个 v4（比循环更快） |
| `nil()` | 全零 UUID |
| `validate(s)` | 校验 8-4-4-4-12 十六进制格式 |

> 随机源基于时间种子 LCG，**非密码学安全**。

## std.sqlite —— SQLite 数据库访问

需系统安装 `sqlite3.exe` 且在 PATH 中（底层经 `os.exec_stdin` 调用 sqlite3 CLI）。

| 函数 | 说明 |
|---|---|
| `query(db, sql)` | 查询，返回行数组（每行为 `{列名: 值}` 字典） |
| `exec(db, sql)` | 非查询 SQL（建表 / 增删改），返回原始输出 |
| `tables(db)` | 所有表名数组 |
| `columns(db, table)` | 列的 PRAGMA 信息（dict 数组） |
| `count(db, table)` | 表行数 |

```XLang
import std.sqlite;
std.sqlite.exec("test.db", "CREATE TABLE IF NOT EXISTS t(id INTEGER, name TEXT)");
std.sqlite.exec("test.db", "INSERT INTO t VALUES(1,'Tom')");
print(std.sqlite.query("test.db", "SELECT * FROM t"));   // [{id: 1, name: Tom}]
```

---

# 二、std/math/ 目录模块

导入方式 `import std.math;`（全部合并）或 `import std.math.trig;`（单文件）。

## math.x —— 基础数学

`abs` `pow` `sqrt` `max` `min` `factorial` `gcd` `lcm` `is_prime` `clamp` `sign` `floor` `ceil` `round`

常量：`PI = 3.141592653589793`、`E = 2.718281828459045`

## trig.x —— 三角

`sin` `cos` `tan` `cot` `asin` `acos` `atan` `atan2` `deg2rad` `rad2deg`（含内部 `sin_reduced` `atan_reduced`）

## figure.x —— 图形周长/面积/体积

- `Perimeter.circle/square/rect/regular`、`Area.circle/square/rect/parallelogram/triangle/heron/trapezoid/rhombus/sector/regular`、`Volume.sphere/cylinder/cuboid/cone/cube/cone_frustum/sphere_cap/ellipsoid/torus`
- 通用：`distance` `midpoint` `slope` `point_line_distance` `triangle_area_coord` `polygon_perimeter`

## complex.x —— 复数

`cadd` `csub` `cmul` `cdiv` `cmod` `cconj` `carg`

## vector.x —— 向量

`vdot` `vcross` `vnorm` `vnormalize` `vadd` `vsub` `vscale` `vangle`

## matrix.x —— 矩阵

`mmul` `mtranspose` `mdet` `minverse` `madd` `mscale` `midentity`

## linear_algebra.x

`mat_vec_mul` `outer` `solve_linear`

## random.x —— 随机

`srand` `rand` `rand_int` `rand_float` `rand_bool` `rand_choice` `shuffle` `gauss`

## statistics.x

`sum` `mean` `median` `variance` `stddev` `arr_min` `arr_max`

## calculus.x

`exp` `ln` `derivative` `integrate` `integrate_simpson`

## probability.x

`binomial` `poisson` `geometric` `normal_pdf` `expected`

## algebra.x

`solve_quadratic` `poly_eval` `poly_add` `poly_mul` `poly_derivative`

## geometry.x

`polygon_area` `point_in_polygon` `point_segment_distance` `line_intersection` `circles_overlap`

## optimization.x

`golden_min` `golden_max` `least_squares`

## numerical_methods.x

`bisection` `newton_root` `secant` `fixed_point`

## differential_equations.x

`euler` `rk4`

## number_theory.x

`next_prime` `prime_factors` `totient` `mod_pow` `is_coprime`

## combinatorics.x

`perm` `comb` `catalan` `stirling2` `bell` `derangements`

## discrete_math.x

`fibonacci` `divisors` `digit_sum` `binary_search` `is_perfect`

## graph_theory.x

`bfs` `dfs` `dijkstra` `has_path`

## topology.x

`euclid_dist` `manhattan_dist` `chebyshev_dist` `hausdorff_dist` `in_ball`

## set_theory.x

`set_has` `set_union` `set_intersect` `set_diff` `set_symdiff` `set_subset` `set_equal`

## logic.x

`xor` `implies` `iff` `nand` `nor` `majority`

## category_theory.x

`compose` `id` `constant` `apply` `flip` `curry`

> 注意：`compose` / `curry` 属于高阶函数，**仅在解释器下可用**；LLVM 原生编译后端暂不支持「以函数为参数的高阶调用」。

## unit.x —— 单位换算

| 函数 | 说明 |
|---|---|
| `convert(value, fu, tu)` | 通用换算（长度 / 质量 / 数据 / 时间 / 面积 / 速度 / 温度） |
| `convert_str(value, fu, tu)` | 换算并返回带单位的字符串 |

支持单位：长度 `m km cm mm mi yd ft in nmi`；质量 `kg g mg t lb oz`；数据 `B KB MB GB TB KiB MiB GiB TiB`；时间 `s ms us min h d week`；面积 `m2 km2 cm2 ha acre ft2`；速度 `mps kmh mph kn`；温度 `c f k`。

```XLang
import std.math;
print(std.math.convert(1, "km", "m"));    // 1000
print(std.math.convert(100, "f", "c"));   // 37.777...
```

---

# 三、std/data/ 目录模块 —— 数据结构

导入 `import std.data;`（合并）或 `import std.data.heap;`（单文件）。

## data.x —— 栈 / 队列 / 双端队列 / 链表

类：`Stack` `Queue` `Deque` `LinkedList`
- `Stack`：`push` `pop` `peek` `is_empty`（`new(size)`）
- `Queue`：`enqueue` `dequeue` `peek` `is_empty`
- `Deque`：`push_front` `push_back` `pop_front` `pop_back` `len`
- `LinkedList`：`append` `prepend` `find` `remove` `len`

## heap.x —— 堆

类：`MinHeap` `MaxHeap`，方法 `new` `size` `peek` `push` `pop`；函数 `heapify` `heap_sort`

## hash.x —— 哈希工具

`char_value` `xor32` `mulmod32` `fnv1a` `crc32` `base64_encode` `base64_decode`

## search.x —— 哈希表与查找

类：`HashTable`（`put` `get` `contains` `remove`）；函数 `binary_search_lower` `upper_bound` `interpolation_search`

## sort.x —— 排序

`quick_sort` `merge_sort` `insertion_sort` `counting_sort` `radix_sort`（及 `cmp_asc` `cmp_desc`）

## tree.x —— 二叉搜索树

类：`BST`，方法 `insert` `contains` `min` `max` `remove` `preorder` `inorder` `postorder` `levelorder`

## unionfind.x —— 并查集

类：`UnionFind`，方法 `find` `union` `connected` `component_count`

## graph.x —— 图算法

`topological_sort` `kruskal_mst` `prim_mst` `scc`

## stralgo.x —— 字符串算法

`prefix_function` `kmp_search` `edit_distance` `lcs`

---

# 四、std/net/ 目录模块 —— 网络

导入 `import std.net;`。

## http.x —— HTTP

| 函数 | 说明 |
|---|---|
| `request(method, url, headers, body)` | 通用请求 |
| `get(url)` | GET 请求，返回响应文本 |
| `post(url, body)` | POST 请求 |

底层走 `curl` 子进程（方案 A），HTTP/HTTPS 均可。

## url.x —— URL 工具

`parse(u)` `encode(s)` `decode(s)` `query(u)` `join(a,b)` `normalize(u)`

## server.x —— 简易服务端

`gateway(port, handler)` 网关；`accept_req(conn)` 读请求；`respond(conn, body)` 响应

## download.x —— 下载

`wget(url, path)` 下载文件到本地

## mime.x —— MIME

`of(ext)` 扩展名 -> MIME；`ext_of(mime)` MIME -> 扩展名

## net.x —— TCP 封装

`connect` `send` `recv` `recv_all` `close` `listen` `accept` `resolve`

---

# 五、std/re/ 目录模块

见上文「std.re」。

---

# 六、std/opengl/ 目录模块 —— OpenGL 3D 渲染

导入 `import std.opengl;`（也可单文件 `import std.opengl.core;`）。在 `std.xgui` 窗口上创建 OpenGL 上下文渲染 3D 场景；底层经 `dl_*` 调 opengl32.dll / gdi32.dll。

> **浮点坑**：纯浮点 API 必须走内置 `dl_callf`（`dl_call` 会把 Float 位模式塞进整数槽）；`glFrustum` 的 f64 打包实测产出坏矩阵，透视体应在脚本侧手搭（`frustum` 已封装）。

## core.x —— 上下文、呈现与像素读取

| 函数 | 说明 |
|---|---|
| `setup(win)` | 初始化像素格式 + wgl 上下文；成功 1 失败 0 |
| `viewport(x, y, w, h)` | 设置视口 |
| `swap()` | 呈现后备缓冲（双缓冲必须调用，否则永远白屏） |
| `finish()` | 等待所有 GL 命令执行完（读像素前用） |
| `get_error()` | 取 GL 错误码（0=无错，调试用） |
| `load_matrix(m)` | 装载 4x4 列主序矩阵（16 元素列表，m[12..14] 为平移分量）——模型视图变换的推荐方式 |
| `get_mat(pname)` | 读回当前矩阵栈（pname 用 `PROJ_MAT`=5895 / `MODEL_MAT`=5894），返回 16 元素列表 |
| `read_rgb(x, y)` | 读一个像素 RGB（0-255 三元组，GL 坐标左下角原点）——无头环境验证画面的利器 |

常量（模块状态）：`QUADS`=7、`TRIANGLES`=4、`PROJ`=5889（GL_PROJECTION）、`MODEL`=5888（GL_MODELVIEW）。

## mat.x —— 矩阵管线

| 函数 | 说明 |
|---|---|
| `mat_proj()` / `mat_model()` | 切到投影 / 模型视图矩阵（5889 / 5888 勿混） |
| `load_id()` | 单位化当前矩阵 |
| `frustum(l, r, b, t, n, f)` | 手搭列主序透视体（经 `load_matrix` 装载；调用前应 `mat_proj` + `load_id`） |
| `rotate_f(a, x, y, z)` | 旋转（角度制） |
| `translate_f(x, y, z)` / `scale_f(x, y, z)` | 平移 / 缩放 |

FPS 相机标准顺序（先平移后旋转）：

```XLang
std.opengl.mat_model();
std.opengl.load_id();
std.opengl.translate_f(-cx, -cy, -cz);
std.opengl.rotate_f(-yaw * 57.29578, 0.0, 1.0, 0.0);
```

## draw.x —— 即时模式图元

| 函数 | 说明 |
|---|---|
| `clear_color(r, g, b)` | 清屏色（0-1 浮点，自动补 A=1） |
| `clear()` | 清颜色 + 深度缓冲 |
| `depth_test(on)` | 深度测试开关（开时顺带 glDepthFunc(GL_LESS)） |
| `begin(mode)` / `end()` | 图元开始/结束（mode 用 `QUADS` / `TRIANGLES`） |
| `color3f(r, g, b)` | 当前颜色（0-1 浮点） |
| `vertex3i(x, y, z)` / `vertex3f(x, y, z)` | 顶点（整数版体素世界友好） |
| `side_quad(x1,y1,z1, x2,y2,z2, h, r,g,b)` | 竖直四边形（方块侧面） |
| `top_quad(x1,y1, x2,y2, h, r,g,b)` | 水平四边形（顶面） |

```XLang
std.opengl.begin(std.opengl.QUADS);
std.opengl.color3f(0.2, 0.7, 0.3);
std.opengl.vertex3i(0, 0, 0);
std.opengl.vertex3i(4, 0, 0);
std.opengl.vertex3i(4, 0, -4);
std.opengl.vertex3i(0, 0, -4);
std.opengl.end();
```

## ui.x —— 光标控制与窗口内文字

| 函数 | 说明 |
|---|---|
| `cursor_hide()` / `cursor_show()` | 隐藏/显示光标（ShowCursor 计数制，必须配对） |
| `capture(win)` / `release_capture()` | FPS 捕获：把光标限制在窗口客户区内 / 解除 |
| `center_cursor(win)` | 光标回中，返回 `[cx, cy]`（屏幕坐标）供计算相对转动量 |
| `draw_text(x, y, s, r, g, b)` | 客户区画文字（实测部分加速环境无效，窗口内文字建议 `text_set` 更新子控件） |
| `text_set(ctrl, s)` | 更新子控件文本（如 std.xgui.label 创建的 FPS 标签） |

典型 FPS 序列：`cursor_hide()` → `capture(win)` → 每帧 `center_cursor` 取增量 → 绘制 → `swap()` → 退出前 `release_capture()` + `cursor_show()`。
