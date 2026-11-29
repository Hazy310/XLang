// unit.x —— 单位换算（并入 std.math，import std.math 即可用 std.math.convert 等）
// convert(value, fu, tu) -> 换算结果（fu/tu 为源/目标单位；from/to 是保留字故用此名）
// 类别：长度 length / 质量 mass / 温度 temp / 数据 data / 时间 time / 面积 area / 速度 speed
// 约定：同类内换算；跨类或未知单位返回 0.0
// 温度单位：c（摄氏）f（华氏）k（开尔文），特判处理

// 内部：长度 -> 米（米/千米/厘米/毫米/英里/码/英尺/英寸/海里）
fn _len_factor(u) {
    if u == "m" { return 1.0; }
    if u == "km" { return 1000.0; }
    if u == "cm" { return 0.01; }
    if u == "mm" { return 0.001; }
    if u == "mi" { return 1609.344; }
    if u == "yd" { return 0.9144; }
    if u == "ft" { return 0.3048; }
    if u == "in" { return 0.0254; }
    if u == "nmi" { return 1852.0; }
    0.0
}

// 内部：质量 -> 千克（千克/克/毫克/吨/磅/盎司）
fn _mass_factor(u) {
    if u == "kg" { return 1.0; }
    if u == "g" { return 0.001; }
    if u == "mg" { return 0.000001; }
    if u == "t" { return 1000.0; }
    if u == "lb" { return 0.45359237; }
    if u == "oz" { return 0.028349523125; }
    0.0
}

// 内部：数据 -> 字节（B/KB/MB/GB/TB 与 KiB/MiB/GiB/TiB）
fn _data_factor(u) {
    if u == "B" { return 1.0; }
    if u == "KB" { return 1000.0; }
    if u == "MB" { return 1000000.0; }
    if u == "GB" { return 1000000000.0; }
    if u == "TB" { return 1000000000000.0; }
    if u == "KiB" { return 1024.0; }
    if u == "MiB" { return 1048576.0; }
    if u == "GiB" { return 1073741824.0; }
    if u == "TiB" { return 1099511627776.0; }
    0.0
}

// 内部：时间 -> 秒（s/ms/us/min/h/d/week）
fn _time_factor(u) {
    if u == "s" { return 1.0; }
    if u == "ms" { return 0.001; }
    if u == "us" { return 0.000001; }
    if u == "min" { return 60.0; }
    if u == "h" { return 3600.0; }
    if u == "d" { return 86400.0; }
    if u == "week" { return 604800.0; }
    0.0
}

// 内部：面积 -> 平方米（m2/km2/cm2/ha/acre/ft2）
fn _area_factor(u) {
    if u == "m2" { return 1.0; }
    if u == "km2" { return 1000000.0; }
    if u == "cm2" { return 0.0001; }
    if u == "ha" { return 10000.0; }
    if u == "acre" { return 4046.8564224; }
    if u == "ft2" { return 0.09290304; }
    0.0
}

// 内部：速度 -> 米/秒（mps/kmh/mph/kn）
fn _speed_factor(u) {
    if u == "mps" { return 1.0; }
    if u == "kmh" { return 1.0 / 3.6; }
    if u == "mph" { return 0.44704; }
    if u == "kn" { return 1852.0 / 3600.0; }
    0.0
}

// 内部：温度 -> 摄氏度（未知单位返回 NaN）
fn _temp_to_c(v, u) {
    if u == "c" { return v; }
    if u == "f" { return (v - 32.0) * 5.0 / 9.0; }
    if u == "k" { return v - 273.15; }
    0.0 / 0.0
}

// 内部：摄氏度 -> 目标温度单位
fn _temp_from_c(c, u) {
    if u == "c" { return c; }
    if u == "f" { return c * 9.0 / 5.0 + 32.0; }
    if u == "k" { return c + 273.15; }
    0.0 / 0.0
}

// 通用换算入口：convert(value, fu, tu)
// 例：std.math.convert(1.0, "km", "mi") / convert(100.0, "f", "c") / convert(5, "GB", "MiB")
fn convert(value, fu, tu) {
    let v = to_float(value);
    // 温度特判（无因子表）
    if (fu == "c" or fu == "f" or fu == "k") and (tu == "c" or tu == "f" or tu == "k") {
        return std.math._temp_from_c(std.math._temp_to_c(v, fu), tu);
    }
    // 各类线性换算：先转基准单位再转目标
    let f = std.math._len_factor(fu);
    if f > 0.0 {
        let t = std.math._len_factor(tu);
        if t > 0.0 { return v * f / t; }
        return 0.0;
    }
    f = std.math._mass_factor(fu);
    if f > 0.0 {
        let t = std.math._mass_factor(tu);
        if t > 0.0 { return v * f / t; }
        return 0.0;
    }
    f = std.math._data_factor(fu);
    if f > 0.0 {
        let t = std.math._data_factor(tu);
        if t > 0.0 { return v * f / t; }
        return 0.0;
    }
    f = std.math._time_factor(fu);
    if f > 0.0 {
        let t = std.math._time_factor(tu);
        if t > 0.0 { return v * f / t; }
        return 0.0;
    }
    f = std.math._area_factor(fu);
    if f > 0.0 {
        let t = std.math._area_factor(tu);
        if t > 0.0 { return v * f / t; }
        return 0.0;
    }
    f = std.math._speed_factor(fu);
    if f > 0.0 {
        let t = std.math._speed_factor(tu);
        if t > 0.0 { return v * f / t; }
        return 0.0;
    }
    0.0
}

// 内部：判断单位是否可换算（同类）
fn _same_kind(fu, tu) {
    if std.math.convert(1.0, fu, tu) != 0.0 {
        return true;
    }
    if (fu == "c" or fu == "f" or fu == "k") and (tu == "c" or tu == "f" or tu == "k") {
        return true;
    }
    false
}

// 换算并返回字符串（结果 + 单位，便于展示）
fn convert_str(value, fu, tu) {
    to_str(std.math.convert(value, fu, tu)) + " " + tu
}
