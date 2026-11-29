// url.x —— URL 解析/编码（纯字符串，零网络依赖）

// parse(url) -> {scheme, host, port, path, query}
fn parse(u) {
    let scheme = "http";
    let rest = u;
    let p = index_of(rest, "://");
    if p >= 0 {
        scheme = substr(rest, 0, p);
        rest = substr(rest, p + 3, len(rest) - p - 3);
    }
    let host = rest;
    let path = "/";
    let slash = index_of(rest, "/");
    if slash >= 0 {
        host = substr(rest, 0, slash);
        path = substr(rest, slash, len(rest) - slash);
    }
    let port = 80;
    if scheme == "https" { port = 443; }
    let h = host;
    let colon = index_of(h, ":");
    if colon >= 0 {
        host = substr(h, 0, colon);
        port = to_int(substr(h, colon + 1, len(h) - colon - 1));
    }
    let q = index_of(path, "?");
    let query = "";
    if q >= 0 {
        query = substr(path, q + 1, len(path) - q - 1);
        path = substr(path, 0, q);
    }
    let r = {};
    r["scheme"] = scheme;
    r["host"] = host;
    r["port"] = port;
    r["path"] = path;
    r["query"] = query;
    r
}

// encode(s)：URL 百分号编码（保留 A-Za-z0-9~.-_）
fn encode(s) {
    let hex = "0123456789ABCDEF";
    let out = "";
    let i = 0;
    let n = len(s);
    while i < n {
        let c = substr(s, i, 1);
        let code = ord(c);
        let safe = (code >= 48 and code <= 57) or (code >= 65 and code <= 90) or (code >= 97 and code <= 122);
        if safe or c == "~" or c == "." or c == "-" or c == "_" {
            out = out + c;
        } else {
            out = out + "%" + substr(hex, (code / 16) % 16, 1) + substr(hex, code % 16, 1);
        }
        i = i + 1;
    }
    out
}

// decode(s)：%XX 解码
fn decode(s) {
    let hex = "0123456789abcdefABCDEF";
    let out = "";
    let i = 0;
    let n = len(s);
    while i < n {
        let c = substr(s, i, 1);
        if c == "%" and i + 2 < n {
            let hi = index_of(hex, substr(s, i + 1, 1));
            let lo = index_of(hex, substr(s, i + 2, 1));
            if hi >= 0 and lo >= 0 {
                let hv = hi; if hv >= 16 { hv = hv - 6; }
                let lv = lo; if lv >= 16 { lv = lv - 6; }
                out = out + chr(hv * 16 + lv);
                i = i + 3;
            } else {
                out = out + c;
                i = i + 1;
            }
        } else {
            out = out + c;
            i = i + 1;
        }
    }
    out
}

// query(q)：query 字符串 -> dict（键值 decode）
fn query(q) {
    let d = {};
    if q == "" { return d; }
    let parts = split_str(q, "&");
    let k = 0;
    while k < len(parts) {
        let pair = parts[k];
        let e = index_of(pair, "=");
        if e >= 0 {
            let key = substr(pair, 0, e);
            let val = substr(pair, e + 1, len(pair) - e - 1);
            d[std.net.url.decode(key)] = std.net.url.decode(val);
        } else {
            d[std.net.url.decode(pair)] = "";
        }
        k = k + 1;
    }
    d
}

// join(base_url, rel)：URL 相对路径拼接（支持 http(s):// 绝对 URL 直接返回、/ 开头换 path、否则拼目录）
fn join(base, rel) {
    // rel 是绝对 URL
    if index_of(rel, "://") >= 0 { return rel; }
    let b = std.net.url.parse(base);
    // rel 以 / 开头：换 path
    if len(rel) > 0 and substr(rel, 0, 1) == "/" {
        return b["scheme"] + "://" + b["host"] + ":" + b["port"] + rel;
    }
    // rel 以 http:// 开头（无 scheme 但有 //host）
    if len(rel) > 1 and substr(rel, 0, 2) == "//" {
        return b["scheme"] + ":" + rel;
    }
    // 否则拼 base 的目录（去掉 base path 最后一段：找最后一个 /）
    let p = b["path"];
    let last = -1;
    let fi = 0;
    while fi < len(p) {
        if substr(p, fi, 1) == "/" { last = fi; }
        fi = fi + 1;
    }
    let dir = "/";
    if last >= 0 {
        dir = substr(p, 0, last + 1);
    }
    // 去掉 rel 开头的 ./
    while len(rel) >= 2 and substr(rel, 0, 2) == "./" {
        rel = substr(rel, 2, len(rel) - 2);
    }
    b["scheme"] + "://" + b["host"] + ":" + b["port"] + dir + rel
}

// normalize(u)：去掉 /./、处理 /../，返回规范化 URL（仅 path 部分）
fn normalize(u) {
    let p = std.net.url.parse(u);
    let parts = split_str(p["path"], "/");
    let stack = [];
    let i = 0;
    while i < len(parts) {
        let seg = parts[i];
        if seg == ".." {
            if len(stack) > 0 {
                let ns = [];
                let k = 0;
                while k < len(stack) - 1 {
                    ns = ns + [stack[k]];
                    k = k + 1;
                }
                stack = ns;
            }
        } else {
            if seg != "." and seg != "" {
                stack = stack + [seg];
            }
        }
        i = i + 1;
    }
    "/" + join(stack, "/")
}
