// json.x —— JSON 解析与序列化（std 根目录模块）
// 用法：import std.json;   std.json.parse(s) / std.json.stringify(v)
// 表示：对象->dict（键字符串），数组->array，字符串->str，数字->int/float，true/false->bool，null->字符串 "__null__"
// 说明：JSON 数字超出 i32 自动转为 i64；\uXXXX 转义已支持（含代理对）；dict 键必须为字符串
//       解析游标作为参数显式传递（函数返回 [值, 新pos]），无模块级状态，可重入

// 内部：跳过空白，返回新游标
fn _ws(s, pos) {
    let n = len(s);
    while pos < n {
        let c = substr(s, pos, 1);
        if c == " " or c == "\t" or c == "\n" or c == "\r" {
            pos = pos + 1;
        } else {
            break;
        }
    }
    pos
}

// 内部：解析 JSON 字符串（pos 指向开头 "），返回 [字符串, 新pos]
fn _string(s, pos) {
    let n = len(s);
    pos = pos + 1;  // 跳过开头 "
    let out = "";
    while pos < n {
        let c = substr(s, pos, 1);
        if c == "\"" {
            return [out, pos + 1];
        }
        if c == "\\" {
            let e = substr(s, pos + 1, 1);
            pos = pos + 2;
            if e == "n" { out = out + "\n"; }
            elif e == "t" { out = out + "\t"; }
            elif e == "r" { out = out + "\r"; }
            elif e == "\"" { out = out + "\""; }
            elif e == "\\" { out = out + "\\"; }
            elif e == "/" { out = out + "/"; }
            elif e == "u" {
                let r = std.json._unicode(s, pos);
                out = out + r[0];
                pos = r[1];
            }
        } else {
            out = out + c;
            pos = pos + 1;
        }
    }
    [out, pos]
}

// 内部：\uXXXX 转义（含代理对），pos 指向 u 后第 1 位，返回 [字符, 新pos]
fn _unicode(s, pos) {
    let hex = "0123456789abcdefABCDEF";
    let cp = 0;
    let k = 0;
    while k < 4 {
        let hc = substr(s, pos + k, 1);
        let hv = index_of(hex, hc);
        if hv >= 0 {
            if hv >= 16 { hv = hv - 6; }
            cp = cp * 16 + hv;
        }
        k = k + 1;
    }
    pos = pos + 4;
    // 高代理 + \uDC00..\uDFFF 低代理 -> 合并码点
    if cp >= 55296 and cp <= 56319 and pos + 6 <= len(s) and substr(s, pos, 1) == "\\" and substr(s, pos + 1, 1) == "u" {
        let lo = 0;
        let k2 = 0;
        while k2 < 4 {
            let hc = substr(s, pos + 2 + k2, 1);
            let hv = index_of(hex, hc);
            if hv >= 0 {
                if hv >= 16 { hv = hv - 6; }
                lo = lo * 16 + hv;
            }
            k2 = k2 + 1;
        }
        if lo >= 56320 and lo <= 57343 {
            cp = 65536 + (cp - 55296) * 1024 + (lo - 56320);
            pos = pos + 6;
        }
    }
    [chr(cp), pos]
}

// 内部：解析数字，返回 [数值, 新pos]
fn _number(s, pos) {
    let n = len(s);
    let start = pos;
    let c = substr(s, pos, 1);
    if c == "-" { pos = pos + 1; }
    let go = 1;
    while go == 1 and pos < n {
        let ch = substr(s, pos, 1);
        if index_of("0123456789.eE+-", ch) >= 0 {
            pos = pos + 1;
        } else {
            go = 0;
        }
    }
    [str_to_num(substr(s, start, pos - start)), pos]
}

// 内部：解析数组，返回 [数组, 新pos]
fn _array(s, pos) {
    let arr = [];
    pos = pos + 1;  // [
    pos = std.json._ws(s, pos);
    if substr(s, pos, 1) == "]" {
        return [arr, pos + 1];
    }
    let go = 1;
    while go == 1 {
        let r = std.json._value(s, pos);
        arr = arr + [r[0]];
        pos = std.json._ws(s, r[1]);
        let sep = substr(s, pos, 1);
        if sep == "," {
            pos = pos + 1;
        } else {
            if sep == "]" { pos = pos + 1; }
            go = 0;
        }
    }
    [arr, pos]
}

// 内部：解析对象，返回 [dict, 新pos]
fn _dict(s, pos) {
    let d = {};
    pos = pos + 1;  // {
    pos = std.json._ws(s, pos);
    if substr(s, pos, 1) == "}" {
        return [d, pos + 1];
    }
    let go = 1;
    while go == 1 {
        pos = std.json._ws(s, pos);
        let kr = std.json._string(s, pos);
        let key = kr[0];
        pos = std.json._ws(s, kr[1]);
        if substr(s, pos, 1) == ":" { pos = pos + 1; }
        pos = std.json._ws(s, pos);
        let vr = std.json._value(s, pos);
        d[key] = vr[0];
        pos = std.json._ws(s, vr[1]);
        let sep = substr(s, pos, 1);
        if sep == "," {
            pos = pos + 1;
        } else {
            if sep == "}" { pos = pos + 1; }
            go = 0;
        }
    }
    [d, pos]
}

// 内部：解析任意值，返回 [值, 新pos]
fn _value(s, pos) {
    pos = std.json._ws(s, pos);
    let c = substr(s, pos, 1);
    if c == "{" { return std.json._dict(s, pos); }
    if c == "[" { return std.json._array(s, pos); }
    if c == "\"" { return std.json._string(s, pos); }
    if c == "t" { return [true, pos + 4]; }
    if c == "f" { return [false, pos + 5]; }
    if c == "n" { return ["__null__", pos + 4]; }
    std.json._number(s, pos)
}

// 解析 JSON 文本 -> 值
fn parse(s) {
    let r = std.json._value(s, 0);
    r[0]
}

// 字符串转义（序列化用）
fn escape(s) {
    let out = "";
    let i = 0;
    let n = len(s);
    while i < n {
        let c = substr(s, i, 1);
        if c == "\"" { out = out + "\\\""; }
        elif c == "\\" { out = out + "\\\\"; }
        elif c == "\n" { out = out + "\\n"; }
        elif c == "\t" { out = out + "\\t"; }
        elif c == "\r" { out = out + "\\r"; }
        else { out = out + c; }
        i = i + 1;
    }
    out
}

fn stringify_arr(a) {
    let out = "[";
    let i = 0;
    while i < len(a) {
        if i > 0 { out = out + ","; }
        out = out + std.json.stringify(a[i]);
        i = i + 1;
    }
    out + "]"
}

fn stringify_dict(d) {
    let out = "{";
    let ks = keys(d);
    let i = 0;
    while i < len(ks) {
        if i > 0 { out = out + ","; }
        let k = ks[i];
        out = out + "\"" + std.json.escape(k) + "\":" + std.json.stringify(d[k]);
        i = i + 1;
    }
    out + "}"
}

// 值 -> JSON 字符串
fn stringify(v) {
    let t = type(v);
    if t == "str" {
        if v == "__null__" { return "null"; }
        return "\"" + std.json.escape(v) + "\"";
    }
    if t == "dict" { return std.json.stringify_dict(v); }
    if t == "array" { return std.json.stringify_arr(v); }
    if t == "bool" { if v { return "true"; } else { return "false"; } }
    if t == "int" or t == "float" { return to_str(v); }
    to_str(v)
}
