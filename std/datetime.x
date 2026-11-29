// datetime.x —— 日期时间模块（std 根目录，Python datetime 子集）
// 用法：import std.datetime;  std.datetime.strftime(...) 等
// 范围：公历，年份 1~9999；时间戳为 UTC 秒（1970-01-01 起）
// now() 返回 UTC（内置 now() 为 UNIX 微秒时间戳）；本地时间请自行加偏移

// 闰年判断
fn is_leap(y) {
    (y % 4 == 0 and y % 100 != 0) or y % 400 == 0
}

// 某月天数（m: 1-12）
fn days_in_month(y, m) {
    let d = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if m == 2 and std.datetime.is_leap(y) { return 29; }
    return d[m - 1];
}

// 日期合法性
fn is_valid(y, m, d) {
    if m < 1 or m > 12 { return false; }
    if d < 1 or d > std.datetime.days_in_month(y, m) { return false; }
    return true;
}

// 年月日 -> 绝对天数（1970-01-01 = 0；Howard Hinnant 算法）
fn days_from_civil(y, m, d) {
    let yy = y;
    if m <= 2 { yy = y - 1; }
    let era = yy / 400;
    let yoe = yy - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    return era * 146097 + doe - 719468;
}

// 绝对天数 -> [y, m, d]
fn civil_from_days(z) {
    let zz = z + 719468;
    let era = zz / 146097;
    let doe = zz - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + 3;
    if m > 12 { m = m - 12; }
    if m <= 2 { y = y + 1; }
    return [y, m, d];
}

// 星期：0=周一 ... 6=周日
fn day_of_week(y, m, d) {
    let z = std.datetime.days_from_civil(y, m, d);
    let w = (z + 3) % 7;
    if w < 0 { w = w + 7; }
    return w;
}

// 年内第几天（1-366）
fn day_of_year(y, m, d) {
    return std.datetime.days_from_civil(y, m, d) - std.datetime.days_from_civil(y, 1, 1) + 1;
}

// 加 n 天 -> [y, m, d]
fn add_days(y, m, d, n) {
    return std.datetime.civil_from_days(std.datetime.days_from_civil(y, m, d) + n);
}

// 加 n 个月 -> [y, m, d]（日超出时钳制到月末）
fn add_months(y, m, d, n) {
    let yy = y;
    let mm = m + n;
    while mm > 12 { mm = mm - 12; yy = yy + 1; }
    while mm < 1 { mm = mm + 12; yy = yy - 1; }
    let dd = d;
    let dm = std.datetime.days_in_month(yy, mm);
    if dd > dm { dd = dm; }
    return [yy, mm, dd];
}

// 加 n 年 -> [y, m, d]（2/29 钳制到 2/28）
fn add_years(y, m, d, n) {
    let yy = y + n;
    let dm = std.datetime.days_in_month(yy, m);
    let dd = d;
    if dd > dm { dd = dm; }
    return [yy, m, dd];
}

// 两日期相差天数（d2 - d1）
fn days_between(y1, m1, d1, y2, m2, d2) {
    return std.datetime.days_from_civil(y2, m2, d2) - std.datetime.days_from_civil(y1, m1, d1);
}

// 年月日时分秒 -> UTC 秒（i64，1970-01-01 起）
fn to_timestamp(y, m, d, h, mi, s) {
    let days = std.datetime.days_from_civil(y, m, d);
    let t = (days -> i64) * (86400 -> i64);
    t = t + ((h -> i64) * (3600 -> i64));
    t = t + ((mi -> i64) * (60 -> i64));
    t = t + (s -> i64);
    return t;
}

// UTC 秒 -> [y, m, d, h, mi, s]
fn from_timestamp(ts) {
    let days = ts / 86400;
    let secs = ts % 86400;
    if secs < 0 { days = days - 1; secs = secs + 86400; }
    let h = secs / 3600;
    let mi = (secs % 3600) / 60;
    let s = secs % 60;
    let c = std.datetime.civil_from_days(days -> i32);
    return [c[0], c[1], c[2], h, mi, s];
}

// 当前 UTC 时间 -> [y, m, d, h, mi, s]
fn now() {
    let us = now();          // 内置：微秒（Float）
    let ts = us / 1000000.0; // 秒（Float）
    return std.datetime.from_timestamp(ts -> i64);
}

// 补零两位
fn pad2(n) {
    if n < 10 { return "0" + to_str(n); }
    return to_str(n);
}

// strftime 子集：%Y %m %d %H %M %S %j %w %a %A %b %B %%
fn strftime(fmt, y, m, d, h, mi, s) {
    let wd = std.datetime.day_of_week(y, m, d);
    let dy = std.datetime.day_of_year(y, m, d);
    let out = "";
    let i = 0;
    let n = len(fmt);
    while i < n {
        let ch = substr(fmt, i, 1);
        if ch == "%" and i + 1 < n {
            let c2 = substr(fmt, i + 1, 1);
            if c2 == "Y" { out = out + to_str(y); i = i + 2; }
            elif c2 == "m" { out = out + std.datetime.pad2(m); i = i + 2; }
            elif c2 == "d" { out = out + std.datetime.pad2(d); i = i + 2; }
            elif c2 == "H" { out = out + std.datetime.pad2(h); i = i + 2; }
            elif c2 == "M" { out = out + std.datetime.pad2(mi); i = i + 2; }
            elif c2 == "S" { out = out + std.datetime.pad2(s); i = i + 2; }
            elif c2 == "j" { out = out + to_str(dy); i = i + 2; }
            elif c2 == "w" { out = out + to_str(wd); i = i + 2; }
            elif c2 == "b" { out = out + std.datetime.month_abbr(m); i = i + 2; }
            elif c2 == "B" { out = out + std.datetime.month_name(m); i = i + 2; }
            elif c2 == "a" { out = out + std.datetime.weekday_abbr(wd); i = i + 2; }
            elif c2 == "A" { out = out + std.datetime.weekday_name(wd); i = i + 2; }
            elif c2 == "%" { out = out + "%"; i = i + 2; }
            else { out = out + "%" + c2; i = i + 2; }
        } else {
            out = out + ch;
            i = i + 1;
        }
    }
    return out;
}

// 月份全名
fn month_name(m) {
    let a = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    return a[m - 1];
}

// 月份缩写
fn month_abbr(m) {
    let a = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    return a[m - 1];
}

// 星期全名
fn weekday_name(w) {
    let a = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
    return a[w];
}

// 星期缩写
fn weekday_abbr(w) {
    let a = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    return a[w];
}
