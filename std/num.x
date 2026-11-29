// num.x —— 高级数值（std 根目录模块）
// 用法：import std.num;
// 提供：sign clamp lerp remap smoothstep isclose root log_base
//       cumsum diff moving_average normalize rms percentile_rank l2dist
// 说明：自包含（不依赖 std.math），内部辅助：_abs _pow _sqrt _ln
//       本模块函数均不修改入参数组

// 内部：浮点绝对值
fn _abs(x) {
    if x < 0.0 { return -x; }
    x
}

// 内部：base^n（n 为非负整数，循环乘）
fn _pow(base, n) {
    let r = 1.0;
    let b = to_float(base);
    let k = n;
    while k > 0 {
        r = r * b;
        k = k - 1;
    }
    r
}

// 内部：平方根（牛顿迭代，负数返回 0）
fn _sqrt(v) {
    if v <= 0.0 { return 0.0; }
    let x = v;
    let i = 0;
    while i < 40 {
        x = (x + v / x) / 2.0;
        i = i + 1;
    }
    x
}

// 内部：自然对数（x>0，先用 2 的幂归一到 [1,2)，再 atanh 级数）
fn _ln(v) {
    if v <= 0.0 { return 0.0; }
    let x = v;
    let k = 0;
    while x >= 2.0 {
        x = x / 2.0;
        k = k + 1;
    }
    while x < 1.0 {
        x = x * 2.0;
        k = k - 1;
    }
    // ln(x) = 2·atanh((x-1)/(x+1))，x∈[1,2) 时 |y|<=1/3 收敛极快
    let y = (x - 1.0) / (x + 1.0);
    let y2 = y * y;
    let term = y;
    let s = 0.0;
    let i = 1;
    while i <= 25 {
        s = s + term / to_float(i);
        term = term * y2;
        i = i + 1;
    }
    to_float(k) * 0.6931471805599453 + 2.0 * s
}

// 符号函数：正数返回 1，负数返回 -1，零返回 0
fn sign(x) {
    if x > 0 {
        return 1;
    }
    if x < 0 {
        return -1;
    }
    0
}

// 区间截断：把 x 限制到 [lo, hi]
fn clamp(x, lo, hi) {
    if x < lo {
        return lo;
    }
    if x > hi {
        return hi;
    }
    x
}

// 线性插值：t=0 返回 a，t=1 返回 b，t 会被截断到 [0,1]
fn lerp(a, b, t) {
    let tt = std.num.clamp(to_float(t), 0.0, 1.0);
    to_float(a) * (1.0 - tt) + to_float(b) * tt
}

// 区间重映射：把 x 从 [in_lo, in_hi] 线性映射到 [out_lo, out_hi]
// 输入区间为空（两端相等）时返回 out_lo
fn remap(x, in_lo, in_hi, out_lo, out_hi) {
    let span = to_float(in_hi) - to_float(in_lo);
    if span == 0.0 {
        return to_float(out_lo);
    }
    let t = (to_float(x) - to_float(in_lo)) / span;
    to_float(out_lo) + t * (to_float(out_hi) - to_float(out_lo))
}

// 平滑阶跃（Hermite 插值）：x < edge0 返回 0，x > edge1 返回 1
fn smoothstep(edge0, edge1, x) {
    let span = to_float(edge1) - to_float(edge0);
    if span == 0.0 {
        return 0.0;
    }
    let t = std.num.clamp((to_float(x) - to_float(edge0)) / span, 0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// 近似相等判定：|a-b| <= eps（eps 默认场景传 0.0000001）
fn isclose(a, b, eps) {
    std.num._abs(to_float(a) - to_float(b)) <= to_float(eps)
}

// n 次方根：x^(1/n)，牛顿迭代；x<0 且 n 为偶数返回 0
fn root(x, n) {
    let nx = to_float(n);
    if nx <= 0.0 {
        return 0.0;
    }
    let v = to_float(x);
    if v < 0.0 {
        // 负数只接受奇次根：取绝对值求根后回添符号
        if n % 2 == 0 {
            return 0.0;
        }
        return -std.num.root(-v, n);
    }
    if v == 0.0 {
        return 0.0;
    }
    // 初值取 1，迭代 60 次保证高次根收敛
    let g = 1.0;
    let i = 0;
    while i < 60 {
        let gp = std.num._pow(g, n - 1);
        if gp == 0.0 {
            g = g + 1.0;
        } else {
            let gn = ((nx - 1.0) * g + v / gp) / nx;
            if std.num.isclose(gn, g, 0.000000000000001) {
                return gn;
            }
            g = gn;
        }
        i = i + 1;
    }
    g
}

// 任意底对数：log(x)/log(base)，基于自然对数
fn log_base(x, base) {
    if to_float(x) <= 0.0 or to_float(base) <= 0.0 or to_float(base) == 1.0 {
        return 0.0;
    }
    std.num._ln(to_float(x)) / std.num._ln(to_float(base))
}

// 前缀和：返回长度相同的数组，out[i] = a[0]+...+a[i]
fn cumsum(a) {
    let out = [];
    let s = 0;
    for i in 0..len(a) {
        s = s + a[i];
        out = out + [s];
    }
    out
}

// 一阶差分：返回长度 n-1 的数组，out[i] = a[i+1]-a[i]；空/单元素返回 []
fn diff(a) {
    let n = len(a);
    if n < 2 {
        return [];
    }
    let out = [];
    for i in 0..(n - 1) {
        out = out + [a[i + 1] - a[i]];
    }
    out
}

// 滑动平均：窗口 k，返回长度 max(0, n-k+1) 的数组；k<=0 返回 []
fn moving_average(a, k) {
    if k <= 0 {
        return [];
    }
    let n = len(a);
    if k > n {
        return [];
    }
    let out = [];
    // 首窗口求和后滑动更新，避免重复累加
    let s = 0;
    for i in 0..k {
        s = s + a[i];
    }
    out = out + [to_float(s) / to_float(k)];
    let i = k;
    while i < n {
        s = s + a[i] - a[i - k];
        out = out + [to_float(s) / to_float(k)];
        i = i + 1;
    }
    out
}

// 向量归一化（L2）：零向量原样返回
fn normalize(a) {
    let s = 0.0;
    for i in 0..len(a) {
        let d = to_float(a[i]);
        s = s + d * d;
    }
    let norm = std.num._sqrt(s);
    if norm == 0.0 {
        let out = [];
        for i in 0..len(a) {
            out = out + [a[i]];
        }
        return out;
    }
    let out = [];
    for i in 0..len(a) {
        out = out + [to_float(a[i]) / norm];
    }
    out
}

// 均方根：sqrt(Σx²/n)；空数组返回 0
fn rms(a) {
    let n = len(a);
    if n == 0 {
        return 0.0;
    }
    let s = 0.0;
    for i in 0..n {
        let d = to_float(a[i]);
        s = s + d * d;
    }
    std.num._sqrt(s / to_float(n))
}

// 百分位排名：数组中小于等于 x 的元素占比（0..1 的浮点）
fn percentile_rank(a, x) {
    let n = len(a);
    if n == 0 {
        return 0.0;
    }
    let c = 0;
    for i in 0..n {
        if a[i] <= x {
            c = c + 1;
        }
    }
    to_float(c) / to_float(n)
}

// 两点 L2 距离（欧氏距离）：维度取两数组较短者
fn l2dist(a, b) {
    let n = len(a);
    if len(b) < n {
        n = len(b);
    }
    let s = 0.0;
    for i in 0..n {
        let d = to_float(a[i]) - to_float(b[i]);
        s = s + d * d;
    }
    std.num._sqrt(s)
}
