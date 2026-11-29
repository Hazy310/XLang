// std.time —— 高精度计时（kernel32）
// 用法：import std.time;
//   std.time.perf_ms()    高精度单调计时，毫秒（Float，QueryPerformanceCounter/频率）
//   std.time.perf_s()     同上，单位秒（Float）
//   std.time.tick_ms()    系统开机至今毫秒（Int64，GetTickCount64）
//   std.time.sleep_ms(ms) 毫秒休眠（转发 kernel32.Sleep，与 std.io 同款）
//   std.time.bench(fn)    执行无参函数 fn，返回耗时毫秒（Float）——基准测试便捷入口
// 日期/日历换算见 std.datetime（内置 now() 已提供 UNIX 微秒时间戳）。

let kernel = 0;

// 惰性加载 kernel32（模块级状态只初始化一次）
fn ensure() {
    if std.time.kernel == 0 {
        std.time.kernel = dl_open("kernel32.dll");
    }
}

// 系统开机至今毫秒（Int64）
fn tick_ms() {
    std.time.ensure();
    return dl_call(dl_sym(std.time.kernel, "GetTickCount64"), []);
}

// 内部：QPC 原始计数值（Int64）
fn _qpc() {
    std.time.ensure();
    let buf = nat_alloc(8);
    dl_call(dl_sym(std.time.kernel, "QueryPerformanceCounter"), [buf]);
    return nat_get_i64(buf, 0);
}

// 内部：QPC 每秒计数值（Int64）
fn _qpf() {
    std.time.ensure();
    let buf = nat_alloc(8);
    dl_call(dl_sym(std.time.kernel, "QueryPerformanceFrequency"), [buf]);
    return nat_get_i64(buf, 0);
}

// 高精度计时：秒（Float，单调）
fn perf_s() {
    return std.time._qpc() * 1.0 / std.time._qpf();
}

// 高精度计时：毫秒（Float，单调）
fn perf_ms() {
    return std.time._qpc() * 1000.0 / std.time._qpf();
}

// 毫秒休眠（不占 CPU）
fn sleep_ms(ms) {
    std.time.ensure();
    dl_call(dl_sym(std.time.kernel, "Sleep"), [ms]);
}

// 基准测试：执行无参函数 f，返回耗时毫秒（Float）
fn bench(f) {
    let t0 = std.time.perf_ms();
    f();
    return std.time.perf_ms() - t0;
}
