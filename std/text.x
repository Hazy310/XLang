// text.x —— 文本处理（std 根目录模块）

fn contains(s, sub) {
    index_of(s, sub) >= 0
}

fn replace(s, old_str, new_str) {
    let ol = len(old_str);
    if ol == 0 {
        return s;
    }
    let out = "";
    let i = 0;
    let n = len(s);
    while i < n {
        let rest = substr(s, i, n - i);
        let found = index_of(rest, old_str);
        if found < 0 {
            out = out + rest;
            i = n;
        } else {
            out = out + substr(rest, 0, found) + new_str;
            i = i + found + ol;
        }
    }
    out
}

fn split(s, sep) {
    let out = [];
    let n = len(s);
    if sep == "" {
        let i = 0;
        while i < n {
            out = out + [substr(s, i, 1)];
            i = i + 1;
        }
        return out;
    }
    let sl = len(sep);
    let start = 0;
    let i = 0;
    while i < n {
        if substr(s, i, sl) == sep {
            out = out + [substr(s, start, i - start)];
            i = i + sl;
            start = i;
        } else {
            i = i + 1;
        }
    }
    out = out + [substr(s, start, n - start)];
    out
}

fn repeat(s, n) {
    let out = "";
    let i = 0;
    while i < n {
        out = out + s;
        i = i + 1;
    }
    out
}

fn trim(s) {
    trim_str(s)
}

fn count(s, sub) {
    let sl = len(sub);
    if sl == 0 {
        return 0;
    }
    let c = 0;
    let i = 0;
    let n = len(s);
    while i + sl <= n {
        if substr(s, i, sl) == sub {
            c = c + 1;
            i = i + sl;
        } else {
            i = i + 1;
        }
    }
    c
}

fn reverse(s) {
    let out = "";
    let i = len(s) - 1;
    while i >= 0 {
        out = out + substr(s, i, 1);
        i = i - 1;
    }
    out
}

fn pad_left(s, width, ch) {
    let out = s;
    let cs = to_str(ch);
    if cs == "" {
        cs = " ";
    }
    while len(out) < width {
        out = cs + out;
    }
    out
}

fn pad_right(s, width, ch) {
    let out = s;
    let cs = to_str(ch);
    if cs == "" {
        cs = " ";
    }
    while len(out) < width {
        out = out + cs;
    }
    out
}

fn center(s, width, ch) {
    let out = s;
    let cs = to_str(ch);
    if cs == "" {
        cs = " ";
    }
    while len(out) < width {
        if (width - len(out)) % 2 == 0 {
            out = cs + out;
        } else {
            out = out + cs;
        }
    }
    out
}

fn truncate(s, n, suffix) {
    if len(s) <= n {
        return s;
    }
    let head = substr(s, 0, n);
    if suffix != "" {
        return head + suffix;
    }
    head
}
