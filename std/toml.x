// toml.x —— TOML 配置解析与生成（std 根目录模块，纯 XLang 实现）
// 用法：import std.toml;
//   std.toml.parse(text)      -> 嵌套 dict（[a.b] -> root["a"]["b"]）
//   std.toml.load_file(path)  -> 读文件并解析
//   std.toml.stringify(d)     -> 嵌套 dict -> TOML 字符串（子 dict 输出为 section）
//   std.toml.save(path, d)    -> 写入 TOML 文件
// 支持子集：节头 [a.b]、点号键 a.b.c、基本字符串（转义）、字面字符串 '...'
//           整数/浮点（含 _ 分隔符与 +-/eE）、bool、数组（可跨行）、内联表 {k=v}
//           # 注释（行内与整行，均在引号外生效）
// 说明：不支持的语法会被跳过或按字符串兜底，不抛错

// ---------- 基础工具 ----------

// 内部：去除两端空白
fn _trim(s) {
    let a = 0;
    let n = len(s);
    while a < n {
        let c = substr(s, a, 1);
        if c == " " or c == "\t" or c == "\r" or c == "\n" {
            a = a + 1;
        } else {
            break;
        }
    }
    let b = n - 1;
    while b >= a {
        let c = substr(s, b, 1);
        if c == " " or c == "\t" or c == "\r" or c == "\n" {
            b = b - 1;
        } else {
            break;
        }
    }
    if b < a {
        return "";
    }
    substr(s, a, b - a + 1)
}

// 内部：pos 是否在引号内（扫描 s[0..pos) 的未闭合引号）
fn _in_quote(s, pos) {
    let in_dq = 0;  // "..."
    let in_sq = 0;  // '...'
    let i = 0;
    while i < pos {
        let c = substr(s, i, 1);
        if in_dq == 1 {
            if c == "\\" {
                i = i + 1;  // 跳过转义字符
            } elif c == "\"" {
                in_dq = 0;
            }
        } elif in_sq == 1 {
            if c == "'" {
                in_sq = 0;
            }
        } else {
            if c == "\"" {
                in_dq = 1;
            } elif c == "'" {
                in_sq = 1;
            }
        }
        i = i + 1;
    }
    in_dq + in_sq
}

// 内部：去掉引号外的 # 注释
fn _strip_comment(line) {
    let n = len(line);
    let i = 0;
    while i < n {
        if substr(line, i, 1) == "#" and std.toml._in_quote(line, i) == 0 {
            return substr(line, 0, i);
        }
        i = i + 1;
    }
    line
}

// 内部：拆点号路径 "a.b.c" -> ["a","b","c"]（每段去引号）
fn _split_path(p) {
    let parts = [];
    let cur = "";
    let in_dq = 0;
    let in_sq = 0;
    let i = 0;
    let n = len(p);
    while i < n {
        let c = substr(p, i, 1);
        if in_dq == 1 {
            if c == "\"" { in_dq = 0; } else { cur = cur + c; }
        } elif in_sq == 1 {
            if c == "'" { in_sq = 0; } else { cur = cur + c; }
        } elif c == "\"" {
            in_dq = 1;
        } elif c == "'" {
            in_sq = 1;
        } elif c == "." {
            parts = parts + [cur];
            cur = "";
        } else {
            cur = cur + c;
        }
        i = i + 1;
    }
    parts = parts + [cur];
    // 去每段空白
    let out = [];
    let j = 0;
    while j < len(parts) {
        out = out + [std.toml._trim(parts[j])];
        j = j + 1;
    }
    out
}

// 内部：数组切片（字符串键路径用）
fn substr_arr(a, start, cnt) {
    let out = [];
    let i = start;
    while i < start + cnt and i < len(a) {
        out = out + [a[i]];
        i = i + 1;
    }
    out
}

// 内部：按路径在 dict 树中设值（读出-改-写回，兼容值/引用两种 dict 语义）
fn _set_path(d, path, val) {
    if len(path) == 1 {
        d[path[0]] = val;
        return d;
    }
    let k = path[0];
    let sub = d[k];
    if type(sub) != "dict" {
        sub = {};
    }
    sub = std.toml._set_path(sub, std.toml.substr_arr(path, 1, len(path) - 1), val);
    d[k] = sub;
    d
}

// 内部：按路径取 dict 树中的值，取不到返回 fallback
fn _get_path(d, path, fallback) {
    let cur = d;
    let i = 0;
    while i < len(path) {
        let k = path[i];
        if type(cur) != "dict" {
            return fallback;
        }
        let ks = keys(cur);
        let found = 0;
        let j = 0;
        while j < len(ks) {
            if ks[j] == k {
                found = 1;
                break;
            }
            j = j + 1;
        }
        if found == 0 {
            return fallback;
        }
        cur = cur[k];
        i = i + 1;
    }
    cur
}

// ---------- 值解析 ----------

// 内部：解析基本字符串 "..."（含转义），pos 指向开头 "，返回 [值, 新pos]
fn _parse_dq(s, pos) {
    let out = "";
    let n = len(s);
    pos = pos + 1;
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
            elif e == "0" { out = out + chr(0); }
            elif e == "u" {
                // \uXXXX（含代理对）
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
                // 0xD800..0xDBFF 高代理，配 \uDC00..\uDFFF 低代理
                if cp >= 55296 and cp <= 56319 and pos + 6 <= n and substr(s, pos, 1) == "\\" and substr(s, pos + 1, 1) == "u" {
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
                out = out + chr(cp);
            } else {
                out = out + e;
            }
        } else {
            out = out + c;
            pos = pos + 1;
        }
    }
    [out, pos]
}

// 内部：数字串转数值（去 _ 分隔符，有小数点/指数 -> float）
fn _parse_num(t) {
    let s = "";
    let i = 0;
    while i < len(t) {
        let c = substr(t, i, 1);
        if c != "_" {
            s = s + c;
        }
        i = i + 1;
    }
    if index_of(s, ".") >= 0 or index_of(s, "e") >= 0 or index_of(s, "E") >= 0 {
        return to_float(s);
    }
    to_int(s)
}

// 内部：顶层分隔切分（按 sep，跳过引号/[]/{} 内的逗号）
fn _split_top(s, sep) {
    let parts = [];
    let depth = 0;
    let cur = "";
    let in_dq = 0;
    let in_sq = 0;
    let i = 0;
    let n = len(s);
    while i < n {
        let c = substr(s, i, 1);
        if in_dq == 1 {
            cur = cur + c;
            if c == "\\" {
                if i + 1 < n { cur = cur + substr(s, i + 1, 1); }
                i = i + 1;
            } elif c == "\"" {
                in_dq = 0;
            }
        } elif in_sq == 1 {
            cur = cur + c;
            if c == "'" { in_sq = 0; }
        } elif c == "\"" {
            in_dq = 1;
            cur = cur + c;
        } elif c == "'" {
            in_sq = 1;
            cur = cur + c;
        } elif c == "[" or c == "{" {
            depth = depth + 1;
            cur = cur + c;
        } elif c == "]" or c == "}" {
            depth = depth - 1;
            cur = cur + c;
        } elif c == sep and depth == 0 {
            parts = parts + [cur];
            cur = "";
        } else {
            cur = cur + c;
        }
        i = i + 1;
    }
    parts = parts + [cur];
    parts
}

// 内部：解析括号/引号配平后的数组文本（不含外层 []）-> 数组
fn _parse_arr_body(body) {
    let arr = [];
    let parts = std.toml._split_top(body, ",");
    let i = 0;
    while i < len(parts) {
        let t = std.toml._trim(parts[i]);
        if t != "" {
            arr = arr + [std.toml._parse_scalar(t)];
        }
        i = i + 1;
    }
    arr
}

// 内部：解析内联表 {k=v, ...} -> dict
fn _parse_inline(body) {
    let d = {};
    let parts = std.toml._split_top(body, ",");
    let i = 0;
    while i < len(parts) {
        let t = std.toml._trim(parts[i]);
        if t != "" {
            let eq = index_of(t, "=");
            if eq > 0 {
                let k = std.toml._trim(substr(t, 0, eq));
                let kparts = std.toml._split_path(k);
                let v = std.toml._parse_scalar(std.toml._trim(substr(t, eq + 1, len(t) - eq - 1)));
                d = std.toml._set_path(d, kparts, v);
            }
        }
        i = i + 1;
    }
    d
}

// 内部：解析单个标量文本（已去空白、括号配平）
fn _parse_scalar(t) {
    let c0 = substr(t, 0, 1);
    if c0 == "\"" {
        let r = std.toml._parse_dq(t, 0);
        return r[0];
    }
    if c0 == "'" {
        // 字面字符串：不转义，到下一个 ' 为止
        let end = index_of(substr(t, 1, len(t) - 1), "'");
        if end >= 0 {
            return substr(t, 1, end);
        }
        return substr(t, 1, len(t) - 1);
    }
    if c0 == "[" {
        return std.toml._parse_arr_body(substr(t, 1, len(t) - 2));
    }
    if c0 == "{" {
        return std.toml._parse_inline(substr(t, 1, len(t) - 2));
    }
    if t == "true" { return true; }
    if t == "false" { return false; }
    std.toml._parse_num(t)
}

// ---------- 顶层解析 ----------

// 解析 TOML 文本 -> 嵌套 dict
fn parse(text) {
    let root = {};
    let path = [];  // 当前节路径
    let lines = split_str(text, "\n");
    let li = 0;
    let pend = "";  // 跨行数组/内联表的缓冲
    while li < len(lines) {
        let raw = lines[li];
        li = li + 1;
        let line = "";
        if pend == "" {
            line = std.toml._trim(std.toml._strip_comment(raw));
        } else {
            // 跨行续接：去掉注释后拼接
            line = std.toml._trim(std.toml._strip_comment(raw));
            pend = pend + " " + line;
            // 检查配平
            let depth = 0;
            let k = 0;
            let in_dq = 0;
            let in_sq = 0;
            while k < len(pend) {
                let c = substr(pend, k, 1);
                if in_dq == 1 {
                    if c == "\\" { k = k + 1; } elif c == "\"" { in_dq = 0; }
                } elif in_sq == 1 {
                    if c == "'" { in_sq = 0; }
                } elif c == "\"" { in_dq = 1; }
                elif c == "'" { in_sq = 1; }
                elif c == "[" or c == "{" { depth = depth + 1; }
                elif c == "]" or c == "}" { depth = depth - 1; }
                k = k + 1;
            }
            if depth > 0 {
                continue;
            }
            line = pend;
            pend = "";
        }
        if line == "" {
            continue;
        }
        // 节头 [a.b]（含 [[array of tables]] 子集：按最后一段追加）
        if substr(line, 0, 1) == "[" {
            let dbl = 0;
            if substr(line, 1, 1) == "[" {
                dbl = 1;
            }
            let close = index_of(line, "]");
            let inner = substr(line, 1 + dbl, close - 1 - dbl);
            let sparts = std.toml._split_path(inner);
            if dbl == 1 {
                // [[a.b]] -> root.a.b 为表数组，新表追加
                let parent = std.toml._get_path(root, sparts, []);
                if type(parent) != "array" {
                    parent = [];
                }
                parent = parent + [{}];
                root = std.toml._set_path(root, sparts, parent);
                path = sparts + ["#" + to_str(len(parent) - 1)];
                // "#N" 键占位：_set_path 走 dict 分支，这里改为直接定位
                path = sparts;
                // 表数组成员的后续键值：简化为作用于该数组最后一个元素无法直接表达，
                // 退化为把键写到 parent 数组之外（不推荐在 [[...]] 下再写键，需用 {..} 内联）
            } else {
                root = std.toml._set_path(root, sparts, std.toml._get_path(root, sparts, {}));
                path = sparts;
            }
            continue;
        }
        // key = value
        let eq = -1;
        let i2 = 0;
        while i2 < len(line) {
            if substr(line, i2, 1) == "=" and std.toml._in_quote(line, i2) == 0 {
                eq = i2;
                break;
            }
            i2 = i2 + 1;
        }
        if eq <= 0 {
            continue;  // 非 key=value 行，跳过
        }
        let key = std.toml._trim(substr(line, 0, eq));
        let vtext = std.toml._trim(substr(line, eq + 1, len(line) - eq - 1));
        // 检查值是否括号配平，不配平则续行
        let depth = 0;
        let k = 0;
        let in_dq = 0;
        let in_sq = 0;
        while k < len(vtext) {
            let c = substr(vtext, k, 1);
            if in_dq == 1 {
                if c == "\\" { k = k + 1; } elif c == "\"" { in_dq = 0; }
            } elif in_sq == 1 {
                if c == "'" { in_sq = 0; }
            } elif c == "\"" { in_dq = 1; }
            elif c == "'" { in_sq = 1; }
            elif c == "[" or c == "{" { depth = depth + 1; }
            elif c == "]" or c == "}" { depth = depth - 1; }
            k = k + 1;
        }
        if depth > 0 {
            pend = vtext;
            continue;
        }
        let val = std.toml._parse_scalar(vtext);
        let kparts = std.toml._split_path(key);
        // 完整路径 = 当前节路径 + 键路径
        let full = [];
        let j = 0;
        while j < len(path) {
            full = full + [path[j]];
            j = j + 1;
        }
        let j2 = 0;
        while j2 < len(kparts) {
            full = full + [kparts[j2]];
            j2 = j2 + 1;
        }
        root = std.toml._set_path(root, full, val);
    }
    root
}

// 读文件并解析
fn load_file(file) {
    std.toml.parse(read_file(file))
}

// ---------- 序列化 ----------

// 内部：值 -> TOML 标量文本
fn _value_str(v) {
    let t = type(v);
    if t == "str" {
        return "\"" + std.toml._esc(v) + "\"";
    }
    if t == "bool" {
        if v { return "true"; }
        return "false";
    }
    if t == "array" {
        let out = "[";
        let i = 0;
        while i < len(v) {
            if i > 0 { out = out + ", "; }
            out = out + std.toml._value_str(v[i]);
            i = i + 1;
        }
        return out + "]";
    }
    if t == "dict" {
        let out = "{ ";
        let ks = keys(v);
        let i = 0;
        while i < len(ks) {
            if i > 0 { out = out + ", "; }
            out = out + ks[i] + " = " + std.toml._value_str(v[ks[i]]);
            i = i + 1;
        }
        return out + " }";
    }
    to_str(v)
}

// 内部：字符串转义
fn _esc(s) {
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

// 内部：递归输出（prefix 为节路径数组）
fn _emit(d, prefix) {
    let out = "";
    let ks = keys(d);
    // 先输出本层标量/数组/内联表
    let i = 0;
    while i < len(ks) {
        let k = ks[i];
        if type(d[k]) != "dict" {
            out = out + k + " = " + std.toml._value_str(d[k]) + "\n";
        }
        i = i + 1;
    }
    // 再输出子 dict 节
    let i2 = 0;
    while i2 < len(ks) {
        let k = ks[i2];
        if type(d[k]) == "dict" {
            let sub = d[k];
            if len(keys(sub)) > 0 {
                let sp = "";
                let j = 0;
                while j < len(prefix) {
                    sp = sp + prefix[j] + ".";
                    j = j + 1;
                }
                sp = sp + k;
                out = out + "\n[" + sp + "]\n";
                out = out + std.toml._emit(sub, prefix + [k]);
            }
        }
        i2 = i2 + 1;
    }
    out
}

// 嵌套 dict -> TOML 字符串
fn stringify(d) {
    std.toml._emit(d, [])
}

// 写入 TOML 文件
fn save(file, d) {
    write_file(file, std.toml.stringify(d))
}
