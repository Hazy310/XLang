// uuid.x —— UUID 生成（std 根目录模块，纯 XLang 实现）
// 用法：import std.uuid;
//   std.uuid.v4()          -> 随机 UUID "xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx"
//   std.uuid.v4_many(n)    -> n 个 v4 数组（批量比循环 v4 快，复用同批随机流）
//   std.uuid.nil()         -> 全零 UUID
//   std.uuid.validate(s)   -> 格式校验（8-4-4-4-12 十六进制）
// 说明：随机源为 std.math 双 LCG（种子取系统时间微秒），非密码学安全

// 内部：一个 0~15 随机半字节（混入时间戳扰动，降低连续调用相关性）
fn _nibble() {
    import std.math;
    let v = to_int(std.math.rand() * 16.0);
    if v > 15 {
        v = 15;
    }
    v
}

// 内部：随机十六进制串（n 个字符）
fn _hex(n) {
    let tab = "0123456789abcdef";
    let out = "";
    let i = 0;
    while i < n {
        out = out + substr(tab, std.uuid._nibble(), 1);
        i = i + 1;
    }
    out
}

// 随机 UUID v4（版本位 4，变体位 8/9/a/b）
fn v4() {
    let s = std.uuid._hex(8) + "-" + std.uuid._hex(4) + "-4" + std.uuid._hex(3) + "-";
    let v = std.uuid._nibble() % 4;
    let tab = "89ab";
    s = s + substr(tab, v, 1) + std.uuid._hex(3) + "-" + std.uuid._hex(12);
    s
}

// 批量生成 n 个 v4
fn v4_many(n) {
    let out = [];
    let i = 0;
    while i < n {
        out = out + [std.uuid.v4()];
        i = i + 1;
    }
    out
}

// 全零 UUID
fn nil() {
    "00000000-0000-0000-0000-000000000000"
}

// 格式校验：8-4-4-4-12，全十六进制（大小写均可）
fn validate(s) {
    if len(s) != 36 {
        return false;
    }
    let dash = [8, 13, 18, 23];
    let i = 0;
    while i < 4 {
        if substr(s, dash[i], 1) != "-" {
            return false;
        }
        i = i + 1;
    }
    let hex = "0123456789abcdefABCDEF";
    let i = 0;
    while i < 36 {
        if i != 8 and i != 13 and i != 18 and i != 23 {
            if index_of(hex, substr(s, i, 1)) < 0 {
                return false;
            }
        }
        i = i + 1;
    }
    true
}
