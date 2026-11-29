// path.x —— 路径操作
fn norm(p) {
    let out = "";
    let i = 0;
    while i < len(p) {
        let ch = substr(p, i, 1);
        if ch == "\\" {
            ch = "/";
        }
        out = out + ch;
        i = i + 1;
    }
    out
}
fn join(a, b) {
    if len(a) == 0 { return b; }
    if len(b) == 0 { return a; }
    let la = substr(a, len(a) - 1, 1);
    if la == "/" or la == "\\" {
        return a + b;
    }
    a + "/" + b
}
fn basename(p) {
    let n = std.path.norm(p);
    let i = len(n) - 1;
    while i >= 0 {
        if substr(n, i, 1) == "/" {
            return substr(n, i + 1, len(n) - i - 1);
        }
        i = i - 1;
    }
    n
}
fn dirname(p) {
    let n = std.path.norm(p);
    let i = len(n) - 1;
    while i >= 0 {
        if substr(n, i, 1) == "/" {
            return substr(n, 0, i);
        }
        i = i - 1;
    }
    "."
}
fn ext(p) {
    let b = std.path.basename(p);
    let i = len(b) - 1;
    while i >= 0 {
        if substr(b, i, 1) == "." {
            return substr(b, i + 1, len(b) - i - 1);
        }
        i = i - 1;
    }
    ""
}
