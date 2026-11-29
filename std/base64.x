// base64.x —— Base64 编解码（std 根目录模块，纯 XLang 实现）
// 用法：import std.base64;
//   std.base64.encode(s)        -> 标准字母表编码
//   std.base64.encode_url(s)    -> URL 安全字母表（- _）
//   std.base64.decode(s)        -> 解码（自动兼容两种字母表，忽略空白/换行）
//   std.base64.decode_str(s)    -> decode 的别名
// 说明：输入按字符（字节）处理；编码补 = 填充；解码遇非法字符跳过

// 内部：标准字母表
fn _tab() {
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
}

// 内部：URL 安全字母表
fn _tab_url() {
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
}

// 编码（tab 指定字母表，内部共用）
fn encode_tab(s, tab) {
    let out = "";
    let n = len(s);
    let i = 0;
    while i < n {
        let c1 = substr(s, i, 1);
        if c1 == "" {
            break;  // len 按字节、substr 按字符：s 含多字节字符时末尾越界返回空串
        }
        let b1 = ord(c1);
        let c2 = substr(s, i + 1, 1);
        let c3 = substr(s, i + 2, 1);
        if c3 != "" {
            let b2 = ord(c2);
            let b3 = ord(c3);
            out = out + substr(tab, to_int(b1 / 4), 1);
            out = out + substr(tab, to_int((b1 % 4) * 16 + b2 / 16), 1);
            out = out + substr(tab, to_int((b2 % 16) * 4 + b3 / 64), 1);
            out = out + substr(tab, b3 % 64, 1);
            i = i + 3;
        } elif c2 != "" {
            // 剩 2 字节 -> 3 字符 + "="
            let b2 = ord(c2);
            out = out + substr(tab, to_int(b1 / 4), 1);
            out = out + substr(tab, to_int((b1 % 4) * 16 + b2 / 16), 1);
            out = out + substr(tab, to_int((b2 % 16) * 4), 1);
            out = out + "=";
            i = n;
        } else {
            // 剩 1 字节 -> 2 字符 + "=="
            out = out + substr(tab, to_int(b1 / 4), 1);
            out = out + substr(tab, to_int((b1 % 4) * 16), 1);
            out = out + "==";
            i = n;
        }
    }
    out
}

// 编码（标准字母表）
fn encode(s) {
    std.base64.encode_tab(s, std.base64._tab())
}

// 编码（URL 安全字母表，无填充差异，仍补 = 便于长度对齐）
fn encode_url(s) {
    std.base64.encode_tab(s, std.base64._tab_url())
}

// 内部：单字符 -> 6bit 值（兼容两种字母表），非法返回 -1
fn _val(c) {
    let v = index_of(std.base64._tab(), c);
    if v < 0 {
        v = index_of(std.base64._tab_url(), c);
    }
    v
}

// 解码：自动跳过空白/换行/非法字符与 = 填充
fn decode(s) {
    let out = "";
    let n = len(s);
    let buf0 = -1;  // 缓冲 1~3 个 6bit 值
    let buf1 = -1;
    let buf2 = -1;
    let i = 0;
    while i < n {
        let c = substr(s, i, 1);
        if c != "=" {
            let v = std.base64._val(c);
            if v >= 0 {
                if buf0 < 0 {
                    buf0 = v;
                } elif buf1 < 0 {
                    buf1 = v;
                } elif buf2 < 0 {
                    buf2 = v;
                } else {
                    // 满 4 个：输出 3 字节
                    out = out + chr(buf0 * 4 + to_int(buf1 / 16));
                    out = out + chr((buf1 % 16) * 16 + to_int(buf2 / 4));
                    out = out + chr((buf2 % 4) * 64 + v);
                    buf0 = -1;
                    buf1 = -1;
                    buf2 = -1;
                }
            }
        }
        i = i + 1;
    }
    // 收尾：剩 2 个值 -> 1 字节；剩 3 个值 -> 2 字节
    if buf2 >= 0 {
        out = out + chr(buf0 * 4 + to_int(buf1 / 16));
        out = out + chr((buf1 % 16) * 16 + to_int(buf2 / 4));
    } elif buf1 >= 0 {
        out = out + chr(buf0 * 4 + to_int(buf1 / 16));
    }
    out
}

// 解码（别名，语义更明确）
fn decode_str(s) {
    std.base64.decode(s)
}
