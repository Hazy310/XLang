# X 编程语言使用文档

## 目录

1. 语言介绍
2. 环境搭建
3. 基础语法
4. 数据类型
5. 运算符
6. 控制流
7. 函数
8. 类与对象
9. 异常处理
10. 模块与导入
11. 内置函数
12. os 系统模块与 fs / env 内置
13. GUI 真窗口界面（win_create / std.guix / std.gui）
14. dl_* 动态库（DLL 加载）
15. unsafe 与内存池
16. NexusFlow 内存模型
17. 网络
18. 生成器（yield）
19. 原生编译器 xc
20. 版本信息

-----------------------------

## 1. 语言介绍

XLang 是一门**嵌入式解释型脚本语言**，核心定位是「安全兜底 + 底层逃逸」：既提供默认的内存安全保障、避免原生 C 指针的各类悬空 / 越界问题，又保留 unsafe 裸指针、手动内存池等底层操作能力，适合需要精细控存、性能敏感的脚本化场景。

XLang 由 Rust 编写，单文件解释器，自带词法 / 语法 / 解释器三层，无需外部依赖即可运行。自带标准库 `std/`、真窗口 GUI（Win32）、DLL 动态加载、网络与 HTTP 等能力。

当前版本：**xlang 0.4.0**。

-----------------------------

## 2. 环境搭建

### 2.1 编译

项目为 Cargo 单包 `xlang`，GUI 已内置到主程序（不再有独立的 `xlang-gui` 子包）。

```
cargo build --release        # 编译 xlang.exe（真窗口 GUI 已包含其中）
```

产物位于 `target\release\`，标准库在同目录 `std/`。

### 2.2 运行方式

```
xlang.exe run test.x            # 运行 .x 脚本
xlang.exe run -                 # 从 stdin 读取源码直接运行（IDE 直跑）
xlang.exe --version             # 输出版本号
xlang.exe                       # 无参数直接进入 REPL
```

命令行选项：

```
xlang.exe run test.x --typecheck=true   # 开启全局静态类型检查
xlang.exe run test.x --clean=true       # 关闭运行提示信息（静默模式）
```

脚本参数（`--` 开头的 CLI 选项除外）会收集进脚本内的 `args` 数组，可通过 `args[0]`、`args[1]` 访问。

> **REPL**：无参数运行进入交互式解释器，提示符 `>>>`，多行语句自动续行 `...`，输入 `exit` 或 `quit` 退出，变量跨行持久保留。

### 2.3 REPL 常驻会话（免进程冷启动）

XLang 每次 `xlang.exe run file.x` 都是**独立进程**，其中 Windows 进程启动（进程创建 + Defender 扫描）约占 35-45ms，而解释器本身的解析 + 执行仅约 0.5ms。若需反复运行脚本并追求极速，可在 **REPL 常驻会话**内用 `run("file.x")` 执行，复用同一个解释器进程，**省去每次的进程启动开销**（实测约 1ms-2ms，比独立进程快约 40 倍）。

```
xlang.exe                # 启动一次常驻 REPL（进程启动只付一次）
>>> run("test15.x")      # 会话内执行文件，复用解释器
>>> run("test_class.x")
```

- `run("file.x")` / `run('file.x')`：会话内读取并执行文件；脚本定义的变量/函数会保留在会话中，供后续命令继续使用。
- 可传参数：`run("file.x", arg1, arg2)`，参数可以是**字面量**或 **REPL 中已有的变量/表达式**，求值后以字符串形式注入脚本的 `args` 数组。
- 时间测量：`run()` 默认打印耗时；`time off` 关闭、`time on`（或 `time`）重新开启。
- 该功能**仅在 REPL 模式可用**。

> **模块缓存**：导入的 std 模块会编译后缓存在 `xlang.exe` 同目录 `.xmodcache/`，二次导入跳过解析显著提速；修改了 `std/` 下任何模块后需删除 `.xmodcache`（`--clean=true` 不清子模块缓存）。

-----------------------------

## 3. 基础语法

### 3.1 变量定义

XLang 与 Rust 一样使用 `let` 定义变量，但没有 `mut`——变量默认就是可变的。支持**类型标注**和**空声明**：

```XLang
let 变量名 = 变量值;          // 普通定义，类型自动推断
let a: i32 = 10;             // 类型标注：i32 / i64 / float / str / bool
let x;                       // 空声明：初始化为 null，稍后赋值
let _ = 123;                 // 下划线开头的变量/占位符（丢弃值）
变量名 = 变量值;              // 重新赋值，变量需提前定义
```

```XLang
let num = 10;
let name = "XLang";
let flag = true;
let r;            // null
r = 12;           // 此时 r 的值为 12
```

### 3.2 常量定义

```XLang
const 常量名 = 常量值;
const XNAME = "XLANG";
XNAME = "C";  // 出错：常量不可重新赋值
```

### 3.3 注释

```XLang
// 行注释
/* 块注释
   可跨多行 */
```

### 3.4 输入输出

```XLang
print(expr);        // 输出任意值到控制台
let s = input();    // 读取一行输入；输入结束（EOF）返回字符串 "__EOF__"
```

### 3.5 分号规则

- **普通语句必须以 `;` 结尾**（表达式语句、赋值、let、const 等）。
- **函数/闭包末尾的返回值不加分号**——函数体最后一个表达式即返回值：

```XLang
fn add(a, b) { a + b }        // 不加分号，返回 a+b
fn add2(a, b) { return a + b; }  // 显式 return，必须加分号
```

-----------------------------

## 4. 数据类型

XLang 是动态类型语言，变量可以随时切换类型。支持的类型：**整数、浮点数、布尔、字符串、数组、字典、区间、闭包、类实例、null**。

### 4.1 整数（i32 / i64）

整数分 `i32`（默认）与 `i64` 两种。默认整数字面量按 i32 处理；超范围或标注 i64 时用 64 位。

```XLang
let n = 42;            // i32
let big: i64 = 100000000000;  // 64 位大整数
let b = 100000000000;  // 超过 i32 范围自动按 i64
```

**显式类型转换（`->`）**：

```XLang
let b = 3000000000;         // 自动 i64
let c = b -> i32;           // i64 -> i32 显式截断转换
let f = 3.99 -> i32;        // float -> i32（3）
let s = 42 -> str;          // int -> str（"42"）
let x = "3.5" -> float;     // str -> float（3.5）
let ok = 1 -> bool;         // int -> bool
```

`->` 支持到 `i32 / i64 / float / str / bool`。

### 4.2 浮点数

```XLang
let pi = 3.14159;
let half = 1.0 / 2.0;   // 0.5
```

### 4.3 布尔值

```XLang
let ok = true;
let no = false;
```

### 4.4 字符串

```XLang
let s = "hello";
let t = s + " world";     // 字符串拼接
let n = len(s);           // 字符串长度（字符安全）
let m = s.len;            // 等价取长度
print("hello ${name}");   // 字符串插值：${表达式} 会被求值替换
let x = 42;
print("x=${x}");          // 输出 x=42
```

支持 `\uXXXX` 转义（Unicode 码点），如 `"\u4f60\u597d"` 显示为 "你好"。

### 4.5 数组

```XLang
let arr = [1, 2, 3, true, "hello"];  // 异构数组
let empty = [];                       // 空数组
print(arr[0]);            // 1，下标从 0 开始
arr[1] = 999;             // 元素赋值
print(len(arr));          // 数组长度
```

### 4.6 字典（dict / map）

```XLang
let dict = { "name": "Tom", "age": 18 };  // 字符串键
let d2 = { name: "Jack", age: 20 };       // 标识符键
let e = {};                                // 空字典
print(dict["name"]);        // 读：Tom
dict["age"] = 19;           // 改值
dict["city"] = "成都";       // 新增键
print(keys(dict));          // 键数组
```

### 4.7 null / 空值

```XLang
let x;          // 空声明到 null
print(x);       // 输出 null
let n = null;   // 显式 null 值
if n == null { print("是空值"); }
```

### 4.8 闭包 / 函数值

```XLang
let f = fn(x) { x * 2 };   // 匿名函数（闭包）
print(f(5));               // 10
```

### 4.9 区间（Range）

```XLang
let r = 1..101;     // 含左右端点
print(r);           // 1..101
print(5.5..10.5);   // 5.5..10.5
```

区间端点可为整数或浮点数，支持负数。区间也用作 `match` 的模式。

-----------------------------

## 5. 运算符

### 5.1 算术运算符

```
+  加（也用于字符串拼接）
-  减（也用作一元负号，如 -n）
*  乘
/  除（整数相除得整数）
%  取模
```

### 5.2 比较运算符

```
==  等于      !=  不等于
<   小于      >   大于
<=  小于等于   >=  大于等于
```

### 5.3 关系比较 `?=`

对两个**数字**做大小比较，返回字符串：大于 `">"`，小于 `"<"`，相等 `"="`。

```XLang
print(3 ?= 5);   // "<"
print(7 ?= 2);   // ">"
print(4 ?= 4);   // "="
```

### 5.4 逻辑运算符

使用关键字 `and` / `or`：

```XLang
if a > 0 and a < 10 { ... }
if a == 0 or a == 100 { ... }
```

### 5.5 逻辑非 `!`

```XLang
if !flag { ... }        // flag 为 false 时进入
let ok = !(a == b);     // 取反整个比较结果
```

### 5.6 赋值与转换

```
=  赋值（let x = 10;  /  x = 20;）
-> 显式类型转换（见 4.1）
```

复合赋值（解析期脱糖为 `x = x op rhs`）：

```
+=  -=  *=  /=  %=  &=  |=  ^=  <<=  >>=
```

```XLang
let x = 10;
x += 5;          // 15
x <<= 2;         // 60
let a = [1, 2];
a[0] *= 10;      // 数组元素复合赋值 → 10
```

> - 复合赋值同样受常量保护：`const` 变量 / 常量数组元素不允许复合赋值。
> - `x += "a"` 等字符串拼接形式也支持（脱糖后走 `+` 语义）。

### 5.6.1 位运算

```XLang
let a = 0xF0 & 0x0F;    // 按位与 → 0
let b = 0xF0 | 0x0F;    // 按位或 → 255
let c = 0xF0 ^ 0x0F;    // 按位异或 → 255
let d = 1 << 4;         // 左移 → 16
let e = -16 >> 2;       // 右移（算术移位，补符号位）→ -4
let f = ~0;             // 位非 → -1
```

> - 位运算仅支持整数（Int / Int64，混合时提升为 Int64），浮点数报错。
> - 二元 `&` 是位与；一元前缀 `&` 仍是取地址，`unsafe &` 不受影响。
> - 移位量超出位宽（≥32 / ≥64）时结果为 0（右移负数为 -1），不会崩溃。

### 5.6.2 进制字面量

```XLang
let h = 0xFF;           // 十六进制 → 255
let b = 0b1010;         // 二进制 → 10
let o = 0o777;          // 八进制 → 511
let big = 0x1FFFFFFFF;  // 超出 i32 自动按 i64 解析
```

### 5.7 优先级

`() 括号` 到 `一元负号 / ! / ~` 到 `* / %` 到 `+ -` 到 `<< >>` 到 `比较（== != < > <= >= ?=）` 到 `&` 到 `^` 到 `|` 到 `and / or` 到 `-> 转换`。

-----------------------------

## 6. 控制流

### 6.1 if / elif / else

```XLang
if a == 1 {
    print("a = 1");
} elif a == 2 {
    print("a = 2");
} else {
    print("其他");
}
```

### 6.2 while

```XLang
let cnt = 0;
while cnt < 5 {
    print(cnt);
    cnt = cnt + 1;
}
```

### 6.3 for 循环（两种语法，均为排他上界）

```XLang
for i in 0..10 { print(i); }      // 输出 0..9
for i from 1 to 5 { print(i); }   // 输出 1..4（to 5 不含 5）
```

### 6.4 break / continue

```XLang
while true {
    if cond { break; }      // 跳出循环
    if skip { continue; }   // 跳过本轮
}
```

### 6.5 match 模式匹配

`match` 是**表达式**：按顺序匹配分支并返回命中分支的值；无任何分支命中且未写 `_` 通配，则运行时报错。

```XLang
let z = 50;
let r = match z {
    1 => "one",
    2 => "two",
    _ => "other"
};
print(r);              // other
```

**字面量模式**（整数 / 浮点 / 字符串 / 布尔 / 负数）：

```XLang
print(match 7 { 7 => "lucky", _ => "no" });   // lucky
```

**区间模式**：`a..b` 表示闭区间 `[a, b]`，subject 落在其中即命中：

```XLang
print(match 5.5 { 1.5..10.5 => "float", _ => "no" }); // float
```

-----------------------------

## 7. 函数

### 7.1 定义与返回值

```XLang
fn add(x, y) { x + y; }        // 末尾表达式即返回值
fn max(a, b) {
    if a > b { return a; }
    return b;
}
```

**返回类型标注（可选）**与 **void**：

```XLang
fn foo(x) -> i64 { x * 2 }     // 声明返回类型 i64（会自动转换）
fn bar() -> str { "hi" }
fn noop() -> void { }          // 返回 void：无返回值
```

> 返回类型可为 `i32 / i64 / float / str / bool / void`；`-> void` 表示不返回值（常用于构造器、纯副作用函数）。

**返回值规则**：函数体最后一个表达式作为返回值（不加分号）；`return` 语句必须加分号。

### 7.2 闭包与捕获

```XLang
let base = 100;
let addbase = fn(x) { x + base };   // 捕获外部变量 base
let count = 0;
let inc = fn() { count = count + 1 };
inc(); inc();
print(count);                        // 2

fn makeAdder(n) { fn(x) { x + n } }
let add7 = makeAdder(7);
print(add7(10));                     // 17
```

### 7.3 数组高阶函数

```XLang
let arr = [3, 1, 2];
print(map(arr, fn(x) { return x * 2; }));        // [6, 2, 4]
print(filter(arr, fn(x) { return x > 1; }));     // [3, 2]
print(reduce(arr, fn(a, b) { return a + b; }, 0)); // 6
print(join(arr, "-"));                           // 3-1-2
print(sort(arr));                                // [1, 2, 3]
```

**方法调用形式（等价）**：数组高阶函数也可以用 `.方法()` 的形式调用，`.len` 可直接取长度：

```XLang
let arr = [3, 1, 2];
print(arr.map(fn(x) { x * 2 }));   // [6, 2, 4]
print(arr.filter(fn(x) { x > 1 }));// [3, 2]
print(arr.reduce(fn(a, b) { a + b }, 0));  // 6
print(arr.join("-"));              // 3-1-2
print(arr.sort());                 // [1, 2, 3]
print(arr.len);                    // 3
print("abc".len);                  // 3（字符串同样支持 .len）
```

> 注意 `in` 只是 `for` 循环的语法组成部分，**不是**表达式（`print(1 in 0..2)` 会报语法错误）。

-----------------------------

## 8. 类与对象

### 8.1 定义、实例化与方法

```XLang
class Person {
    let name;
    let age;
    fn new(self, n, a) {        // 构造函数：第一个参数必须是 self
        self.name = n;
        self.age = a;
    }
    fn say(self) { print("My name is ${self.name}."); }
    static fn hello() { print("hello from Person"); }
}
let p = Person("Tom", 18);  // 自动调用 new
p.say();                    // 调用实例方法
Person.hello();             // 调用静态方法
print(p.name);              // 访问公开字段
```

> **约束**：方法 / 构造器第一个参数**必须显式声明 `self`**；私有字段用 `#` 前缀，仅类内部可访问。方法 / 参数名**不得使用关键字**（如 `class`、`move` 会与关键字冲突）。

### 8.2 私有字段

```XLang
class Secret {
    #let password;
    fn new(self, pwd) { self.#password = pwd; }
    fn getPwd(self) { return self.#password; }
}
let sec = Secret("123456");
print(sec.getPwd());             // 123456
```

### 8.3 继承

```XLang
class Student : Person {
    let id;
    fn new(self, n, a, i) {
        super(n, a);             // 调用父类构造
        self.id = i;
    }
    fn say(self) { print("Student " + self.name + " id:" + self.id); }
}
let s = Student("Jack", 20, 1001);
s.say();                         // 调用重写后的方法
```

支持单继承、父类构造 `super(...)`、方法重写、继承父类方法与字段。

-----------------------------

## 9. 异常处理

使用 `try` / `throw` / `catch`：

```XLang
try {
    throw "程序出错";
} catch (e) {
    print("捕获到异常: " + e);
}
try { throw 100; } catch (e) { print("数字异常: " + e); }
try { throw "内容"; } catch { print("catch 无变量：仅兜底"); }
```

异常支持**跨函数冒泡**和**循环中断**：

```XLang
fn check(n) {
    if n > 10 { throw "数值过大: ${n}"; }
    return n;
}
try { check(20); } catch (e) { print("校验失败: " + e); }
```

-----------------------------

## 10. 模块与导入

### 10.1 导入模块

标准库位于 `xlang.exe` 同级 `std/` 目录，其下模块与文件即标准库。导入语法（无引号，`.` 分隔，`::` 兼容）：

```XLang
import std.math;        // 目录模块：std/math/（init.x + 全部 .x 合并为 std::math）
import std.math.trig;   // 单文件模块：std/math/trig.x
import std.*;           // 通配：std 下所有顶层模块
import std.math.*;      // 通配：std/math 合并为一个模块
import std::math;       // :: 兼容（等价 std.math），保留但不推荐
import "math";          // 旧字符串语法，仍兼容（std 优先，其次 lib/当前目录）
import "lib::re" as r;  // 旧语法 + 可选别名（as）
```

> **无前缀别名**：`import std.math` 后，模块既可用 `std.math` 也可用 `math` 访问：
> ```XLang
> std.math.PI   // 点访问
> std::math::PI // :: 访问
> math.PI       // 无前缀别名
> ```

### 10.2 访问模块成员

```XLang
import std.re;
print(std.re.split("a,b,c", ","));   // [a, b, c]
print(math.PI);                        // 无前缀别名
```

### 10.3 类导入

`import` 支持导入模块内定义的 `class`。导入后通过 `模块名.类名` 实例化、访问静态方法、读字段；实例方法、静态方法、继承（`super()`）与私有字段均可用。

### 10.4 std 标准库目录结构

```
std/
├── math/            # 数学：math.x / trig / figure / complex / vector / matrix
│                    #      random / statistics / calculus / probability / algebra
│                    #      geometry / optimization / numerical_methods / differential_equations
│                    #      number_theory / topology / set_theory / logic / category_theory
│                    #      linear_algebra / discrete_math / combinatorics / graph_theory
│                    #      unit（单位换算）
├── re/              # 正则（字符安全）：split / contains / replace / replace_first
├── data/            # 数据结构：data / heap / graph / sort / tree / unionfind
│                    #      hash / search / stralgo
├── io.x             # 终端 IO / 无阻塞键入（kbhit / getch / gotoxy / sleep_ms ...）
├── time.x           # 高精度计时（perf_ms / tick_ms / bench）
├── physics.x        # 轻量 3D 物理（重力积分 / 跳跃冲量 / 高度图碰撞滑行）
├── net/             # 网络：http / url / server / download / mime / net
├── xgui/            # 真窗口 GUI 控件库（Win32）：core / win / widgets / text
│                    #      event / menu / lists / dialog / draw / gdip / theme
├── opengl/          # OpenGL 3D 渲染：core（上下文/呈现）/ mat（矩阵）/ draw（图元）/ ui（光标）
├── bigint.x         # 大整数运算（超出 i64）
├── json.x           # JSON 解析与序列化
├── xml.x            # XML 解析与查询
├── toml.x           # TOML 解析与生成
├── csv.x            # CSV 读写
├── base64.x         # Base64 编解码（标准 / URL 安全）
├── uuid.x           # UUID v4 生成与校验
├── sqlite.x         # SQLite 访问（经 sqlite3.exe）
├── argparse.x       # 命令行参数解析
├── text.x           # 字符串工具
├── log.x            # 日志（分级 + 写文件）
├── stats.x          # 统计
├── finance.x        # 金融计算
├── graph.x          # 图算法（字典邻接表：dijkstra / bfs / dfs ...）
├── num.x            # 数值工具（sign / clamp / lerp / cumsum ...）
├── datetime.x       # 日期时间
├── path.x           # 路径工具
├── gui.x            # 对话框（MessageBox）
└── guix.x           # 早期真窗口 GUI 控件库（Win32；推荐 std.xgui）
```

每个子目录下的 `init.x` 是模块存在标记（可留空），其余 `.x` 提供函数/常量。各模块的完整函数清单见 `X标准库.md`。

-----------------------------

## 11. 内置函数

内置函数即不依赖 import、解释器原生提供的函数，约 70 余个，按用途分类：

### 11.1 字符串函数

```XLang
len(s)                // 字符串/数组长度
substr(s, start, n)   // 取子串
index_of(s, sub)      // 子串位置，找不到返回 -1
split_str(s, sep)     // 按分隔符拆成数组
trim_str(s)           // 去首尾空白
starts_with(s, p)     // 是否以 p 开头
ends_with(s, p)       // 是否以 p 结尾
chr(code)             // 码点 -> 单字符
ord(ch)               // 单字符 -> 码点
```

### 11.2 数值与转换

```XLang
to_str(x)       // 转字符串（内置）
str_to_num(s)   // 字符串转数字（内置）
to_float(x)     // 转浮点（内置）
to_int(x)       // 转整数（内置）
type(x)         // 返回值类型名
version()       // 版本号（内置）
```

> 数学函数（abs / pow / sqrt / trig 等）已统一移至标准库 `std.math`，需 `import std.math`。

### 11.3 文件函数

```XLang
read_file(path)          // 读取整个文件为字符串
write_file(path, text)   // 覆写文件
append_file(path, text)  // 追加内容
read_lines(path)         // 按行读取为数组
file_line_count(path)    // 文件行数
read_line_at(path, i)    // 读取第 i 行
file_truncate(path, n)   // 截断文件
edit_line(path, i, text) // 替换第 i 行
append_line(path, text)  // 追加一行
append_at_line(path, i, text) // 在第 i 行后插入
file_exists(path)        // 文件是否存在
delete_file(path)        // 删除文件
```

### 11.4 文件系统（fs_*）

```XLang
fs_read(path)       // 读文件（同 read_file）
fs_write(p, s)      // 写文件
fs_append(p, s)     // 追加
fs_exists(p)        // 是否存在
fs_is_dir(p)        // 是否目录
fs_is_file(p)       // 是否文件
fs_listdir(p)       // 列目录（数组）
fs_mkdir(p)         // 创建目录
fs_remove(p)        // 删除文件/目录
fs_cp(a, b)         // 复制
fs_mv(a, b)         // 移动/重命名
fs_size(p)          // 文件大小
```

### 11.5 环境变量（env_*）

```XLang
env_get(name)      // 读取环境变量
env_set(n, v)      // 设置环境变量
env_argv()         // 命令行参数数组
env_cwd()          // 当前工作目录
env_platform()     // 平台名（如 "windows"）
```

### 11.6 网络（net_*）

```XLang
net_connect(host, port)   // TCP 连接
net_send(sock, data)      // 发送
net_recv(sock, n)         // 接收 n 字节
net_recv_all(sock)        // 接收全部
net_close(sock)           // 关闭
net_listen(port)          // 监听
net_accept(srv)           // 接受连接
net_resolve(host)         // 域名解析
net_curl(url, ...)        // HTTP 请求（走 curl 子进程）
net_download(url, path)   // 下载文件
```

### 11.7 字典与其他

```XLang
print(x)          // 输出
input()           // 读一行输入，EOF 返回 "__EOF__"
args              // 脚本命令行参数数组
keys(dict)        // 字典键数组
dict_copy(d)      // 浅拷贝字典
dict_deepcopy(d)  // 深拷贝字典
http_server(port, handler)  // 简易 HTTP 服务器（内置）
```

> 数组高阶函数 `map` / `filter` / `reduce` / `join` / `sort` 见 7.3。

### 11.8 dl_* 动态库加载

用于运行时加载 DLL、调用任意 Win32 / 自定义导出函数。这是 XLang「底层逃逸」的核心通道，详见第 14 章。

```XLang
dl_open(name)        // 加载 DLL，返回句柄
dl_sym(dll, name)    // 取导出函数地址
dl_call(fn, [args])  // 调用（最多 14 个 i64 参数）
dl_cstr(str)         // 字符串 -> 只读 C 字符串指针
dl_str(ptr)          // C 字符串指针 -> 字符串
dl_free(ptr)         // 释放 dl_cstr 分配的指针
dl_wstr(str)         // 字符串 -> UTF-16 宽字符串指针
dl_wcstr(ptr)        // UTF-16 宽字符串指针 -> 字符串
dl_wfree(ptr)        // 释放 dl_wstr 分配的指针
```

-----------------------------

## 12. os 系统模块与 fs / env 内置

`os` 是内置模块，提供 `os.xxx`（点）与 `os::xxx`（双冒号）两种等价的访问方式，**主力用点访问**：

```XLang
// 路径
os.getcwd()      // 当前工作目录
os.chdir(path)   // 切换目录
os.join("a","b") // 拼接路径
os.basename(p)   // 取文件名
os.dirname(p)    // 取目录名
os.split(p)      // 拆分为 [目录, 文件名]
os.splitext(p)   // 拆分扩展名
os.abspath(p)    // 绝对路径
os.sep()         // 路径分隔符
os.home()        // 用户主目录

// 目录
os.listdir(path) // 列出目录项（数组）
os.mkdir(path)   // 创建目录
os.mkdirs(path)  // 递归创建目录
os.rmdir(path)   // 删除空目录

// 文件
os.remove(path)  // 删除文件
os.rename(a, b)  // 重命名/移动
os.exists(path)  // 是否存在
os.isdir(path)   // 是否目录
os.isfile(path)  // 是否文件
os.filesize(path)// 文件大小

// 环境变量
os.getenv(name)    // 读取
os.setenv(n, v)    // 设置
os.unsetenv(name)  // 删除

// 系统
os.name()        // 操作系统名（如 "windows"）
os.system(cmd)   // 执行命令，返回退出码
os.exec(cmd)     // 执行命令，返回 stdout 输出
os.exec_stdin(cmd, input) // 执行命令并喂 stdin，返回 stdout
```

```XLang
print(os.getcwd());
print(os.join("a", "b", "c"));
print(os.name());
```

> `os.xxx` 与 `os::xxx` 完全等价。此外内置还提供更细粒度的 `fs_*`（文件系统，见 11.4）与 `env_*`（环境变量，见 11.5）。

-----------------------------

## 13. GUI 真窗口界面（win_create / std.guix / std.gui）

XLang 0.4 内置**真 Windows 窗口**（不再是 egui 子包），主程序即带 GUI 能力，无需单独 exe。底层由两个 Rust 内置 `win_create` / `win_next` 提供主窗口 + 事件队列，控件全部用 `dl_*` 调用 Win32 系统预定义类（BUTTON / STATIC / EDIT）实现，中文完美支持（全 W 系列）。

### 13.1 内置窗口原语

```XLang
win_create(title, w, h)  // 创建主窗口，返回句柄（自带 WndProc + 事件队列）
win_next(hwnd)           // 取下一个事件 dict {type, ctrl}；type: "close"/"click"
win_flush(hwnd)          // 清空窗口待处理事件队列（防止残留事件连锁触发）
win_wbuf(hwnd)           // 取窗口的零初始化缓冲（底层控件库内部使用）
```

`win_next` 每次先泵消息（PeekMessageW），窗口保持响应；无事件则休眠轮询。

### 13.2 std.guix 控件库

`import std.guix;` 后可用：

```XLang
std.guix.window(title, w, h)      // 建窗口（同 win_create）
std.guix.show(hwnd)               // 显示窗口
std.guix.next(hwnd)               // 取事件（同 win_next）
std.guix.button(parent, id, text, x, y, w, h)  // 按钮，返回控件句柄
std.guix.label(parent, id, text, x, y, w, h)   // 文本标签
std.guix.edit(parent, id, text, x, y, w, h)    // 输入框
std.guix.set_text(ctrl, text)     // 设置控件文本
std.guix.get_text(ctrl)           // 读取控件文本
std.guix.set_font(ctrl, size, name)  // 改字体（CreateFontW，中文名可）
std.guix.move_ctrl(ctrl, x, y, w, h)  // 移动/缩放控件
std.guix.focus(ctrl)              // 聚焦控件
std.guix.enable(ctrl, on)         // 启用(1)/禁用(0)控件
std.guix.icon(hwnd, path)         // 设置窗口图标（logo.ico 放 exe 目录）
std.guix.bg_color(hwnd, r, g, b)  // 设置窗口背景颜色
std.guix.close(hwnd)              // 关闭并销毁窗口
```

### 13.3 事件循环

`win_next` 返回 `dict{type, ctrl}`：`type` 为 `"close"`（窗口关闭）或 `"click"`（控件点击，`ctrl` 为该控件 id）。

```XLang
import std.guix;
let w = std.guix.window("我的窗口", 400, 300);
let b = std.guix.button(w, 1, "点我", 20, 100, 100, 40);
std.guix.show(w);
let running = true;
while running {
    let ev = std.guix.next(w);
    if ev["type"] == "close" { running = false; }
    if ev["type"] == "click" and ev["ctrl"] == 1 {
        std.guix.set_text(b, "被点了");
    }
}
std.guix.close(w);
```

> **注意**：`move` 是关键字，移动控件用 `move_ctrl`；函数/方法/参数名都不能用关键字（如 `class` 用 `cls`）。

### 13.4 std.gui 对话框库

`import std.gui;`，基于 MessageBoxW，中文无乱码：

```XLang
std.gui.msg(title, text)     // 普通消息框（确定）
std.gui.info(title, text)    // 信息框（图标）
std.gui.warn(title, text)    // 警告框
std.gui.error(title, text)   // 错误框
std.gui.confirm(title, text) // 确认框，返回 true(是)/false(否)
std.gui.ask(title, text)     // 询问框（是/否），返回 true/false
```

```XLang
import std.gui;
if std.gui.confirm("退出", "确定要退出吗？") {
    print("用户选择了是");
}
```

### 13.5 完整计算器示例

见项目 `test_calc.x`：纯 XLang 实现数字/四则/小数/连续运算/C/CE/退格/图标，用 `std.guix` 控件 + 状态机。

### 13.6 std.xgui —— 更完整的控件库（推荐）

`std.xgui` 是比 `std.guix` 更完整的新版真窗口控件库（目录模块），在基础窗口/按钮/标签/输入框之上，额外提供复选/单选/分组框、下拉框、列表框、进度条、滑块、位图、菜单栏、文件对话框、取色器等。

```XLang
import std.xgui;
let w = std.xgui.window("示例", 400, 300);
let b = std.xgui.button(w, 1, "点我", 20, 100, 100, 40);
let lb = std.xgui.label(w, 2, "就绪", 20, 40, 200, 24);
std.xgui.show(w);
let running = true;
while running {
    let ev = std.xgui.next(w);
    if ev["type"] == "close" { running = false; }
    if ev["type"] == "click" and ev["ctrl"] == 1 { std.xgui.set_text(lb, "被点了"); }
}
std.xgui.quit(w);   // 事件循环内关窗用 quit（异步），勿用 close
```

完整函数清单（core / win / widgets / text / lists / menu / dialog / draw / gdip / theme）见 `X标准库.md` 的「std.xgui」章节。

> **绘图与主题**：`std.xgui` 还内置三套扩展——`draw`（GDI 立即模式绘图：线/矩形/椭圆/多边形/文字，便捷式与会话式两套 API）、`gdip`（GDI+ 抗锯齿/渐变/曲线/半透明/图片）、`theme`（Windows 视觉样式 uxtheme）。详见 `X标准库.md`。

### 13.7 OpenGL 3D 渲染（std.opengl）

`import std.opengl;`（目录模块 core / mat / draw / ui）。在 `std.xgui` 窗口上创建 OpenGL 上下文渲染 3D 场景，纯脚本 + dl_* 调 opengl32/gdi32 实现：

```XLang
import std.xgui;
import std.opengl;
let w = std.xgui.window("GL", 400, 300);
std.xgui.show(w);
if std.opengl.setup(w) == 1 {          // 像素格式 + wgl 上下文
    std.opengl.mat_proj();
    std.opengl.load_id();
    std.opengl.frustum(-1.0, 1.0, -1.0, 1.0, 0.5, 100.0);  // 手搭透视矩阵
    std.opengl.clear_color(0.1, 0.2, 0.4);
    std.opengl.clear();
    std.opengl.begin(std.opengl.QUADS);
    std.opengl.color3f(1.0, 0.0, 0.0);
    std.opengl.vertex3i(-1, -1, -3);   // ... 其余顶点
    std.opengl.end();
    std.opengl.swap();                  // 双缓冲呈现（必须调用）
}
```

要点：
- 纯浮点 API 必须走 `dl_callf`；透视矩阵用 `frustum` 手搭（`glFrustum` 的 f64 FFI 实测产出坏矩阵）。
- `swap()` 漏调会永远白屏；`read_rgb(x, y)` 可读回像素验证画面。
- FPS 相机配 `ui.x` 的 `capture / center_cursor / cursor_hide`，高精度计时配 `std.time.perf_ms`。

> **关窗安全**：事件循环内请用 `std.xgui.quit(w)`（PostMessage 异步）；`std.guix.close` / `std.xgui.close` 为同步销毁，在循环内调用可能死锁。

-----------------------------

## 14. dl_* 动态库（DLL 加载）

`dl_*` 系列内置让 XLang 能在运行时加载任意 DLL 并调用导出函数，是底层能力扩展的核心通道（GUI、系统调用等均基于此）。完整列表见 11.8。

```XLang
// 示例：调用 user32 的 MessageBoxW
let u = dl_open("user32.dll");
let f = dl_sym(u, "MessageBoxW");
dl_call(f, [0, dl_wstr("内容"), dl_wstr("标题"), 64]);   // 64 = MB_ICONINFORMATION
```

> **约束**：
> - 进制字面量：`0x` 十六进制、`0b` 二进制、`0o` 八进制（如 `0x40` 等价 `64`），超出 i32 范围自动按 i64 解析。
> - `dl_call` 最多传 **14** 个参数（均为 i64）。
> - 中文必须用 W 系列 API + `dl_wstr`（`MessageBoxA` 会乱码）。
> - 返回指针时按需用 `dl_str` / `dl_wcstr` 还原，用完 `dl_free` / `dl_wfree` 释放。

-----------------------------

## 15. unsafe 与内存池

XLang 内置一套手动内存池，用于精细控制内存。所有裸指针操作必须在 `unsafe {}` 块内进行。

```XLang
unsafe {
    // 裸指针操作
}
```

内存池内置函数：

```XLang
mem_global_init()      // 初始化全局内存池
mem_alloc(size)        // 分配内存
mem_free(ptr)          // 释放
mem_rollback()         // 回滚
mem_global_destroy()   // 销毁全局内存池
```

-----------------------------

## 16. NexusFlow 内存模型

XLang 0.4 引入 NexusFlow 内存模型（无 GC / 无引用计数），在语言层面管理区域化内存：对象按生命周期分配到不同区域（arena / scope），区域销毁时批量回收，配合借用检查与生命周期约束保证内存安全。相关关键字：

```XLang
arena  // 声明一个内存区域
scope  // 作用域区域
own    // 拥有所有权
move   // 转移所有权
ref    // 不可变借用（&）
mut_ref// 可变借用（&mut）
weak   // 弱引用（不持有权）
gen    // 区域代（generation）校验
```

```XLang
arena outer: 1024; {        // 区域大小默认按 KB（1024 = 1KB）
    arena inner: 512;       // 子 Arena
    let v = new(inner) Data{val:1};
}   // inner 销毁，inner 内对象全部回收
}   // outer 销毁
```

借用与生命周期规则（编译期检查）：`&` 与 `&mut` 互斥、`move` 后禁止再用原变量、借用期间禁止修改；生命周期绑定引用不越过其区域；Arena 代校验：reset / 重建后旧 `weak` 的 `upgrade` 返回 `null`。

> 此模型按 `test.docx` 规范接入，相关关键字已实现并可通过 `test_nexus_l1.x` 验证。

### 16.1 TideFlow 潮汐内存

TideFlow 是与 NexusFlow 配套的**作用域化批量回收**机制：`tide { }` 块（潮汐块）进入时压入一个潮帧，块内新建的临时对象挂在该帧上，退出即「落潮」整体回收；`ebb;` 语句可手动提前落潮（清空当前作用域局部变量）。

```XLang
tide {                      // 压入潮帧
    let tmp = [1, 2, 3];    // 块内临时对象随潮帧回收
    print(watermark());     // 1（当前潮帧深度，TideFlow 调试 API）
}                           // 落潮：tmp 等临时对象全部回收
print(watermark());         // 0
ebb;                        // 手动落潮：清空当前作用域局部变量
```

**底层模式**（`tide_mode()` 内建，可查可切）：

```XLang
print(tide_mode());       // 0 = rc 记账层（默认）
print(tide_mode("waterline"));  // 切换为 1 = waterline 水位页堆
tide_mode("static");      // 2 = static；非法值报错（仅 0/1/2）
```

- `waterline` 模式下用**水位页堆**分配：`wh_alloc(size)` 分配（小对象 bump、大对象独占页）、`wh_read` / `wh_write` 读写；`ebb;` 会真实回收高于水位的页。
- 也可用环境变量在启动时定模式：`set XLANG_TIDE_MODE=waterline`（支持 `rc` / `waterline` / `static`）。
- `watermark()` 无参数，返回当前潮帧深度；`tide { }` 块可嵌套（深度随之增加）。

-----------------------------

## 17. 网络

XLang 提供两层网络能力：

### 17.1 内置网络（net_*，见 11.6）

TCP 连接 / 收发 / 监听 / 域名解析；HTTP 请求走 `curl` 子进程（方案 A，稳定且无需内置 HTTPS 库）。

### 17.2 std.net 标准库

```XLang
import std.net;
// http.x
std.net.http.request(method, url, headers, body)  // 通用请求
std.net.http.get(url)         // GET
std.net.http.post(url, body)  // POST
// url.x
std.net.url.parse(u)   // 解析为组件字典
std.net.url.encode(s)  // URL 编码
std.net.url.decode(s)  // URL 解码
std.net.url.query(u)   // 查询参数
std.net.url.join(a, b) // 拼接
std.net.url.normalize(u)// 规范化
// server.x
std.net.server.gateway(port, handler)   // 网关
std.net.server.accept_req(conn)         // 读取请求
std.net.server.respond(conn, body)      // 响应
// download.x / mime.x
std.net.download.wget(url, path)  // 下载文件
std.net.mime.of(ext)              // 扩展名 -> MIME 类型
std.net.mime.ext_of(mime)         // MIME -> 扩展名
```

```XLang
import std.net;
print(std.net.http.get("http://example.com"));
```

-----------------------------

## 18. 生成器（yield）

函数体内出现 `yield` 语句时，该函数调用**不立即执行**，而是返回一个**生成器对象**；每次调用生成器的 `.next()` 推进到下一个 `yield` 处并返回其值，函数体执行完后 `.next()` 返回 `0` 哨兵。

```XLang
fn cnt() {
    yield 10;
    yield 20;
    yield 30;
}
let g = cnt();     // 调用返回生成器对象，函数体尚未执行
print(g.next());   // 10
print(g.next());   // 20
print(g.next());   // 30
print(g.next());   // 0（结束后哨兵）
```

生成器可直接用 `for ... in` 遍历（结束即停止，不受哨兵影响）：

```XLang
for x in cnt() { print(x); }   // 10 20 30
```

> **首版限制**：仅支持**平铺 yield**——`yield` 不能出现在 `if` / `while` / `for` 等控制流内部（会报「暂不支持在 if/while/for 内使用 yield」）。上面的 `cnt` 若用循环产出 n 个数需改写为多个平铺 `yield`。

## 19. 原生编译器 xc

除解释执行外，XLang 自带**AOT 原生编译器** `xc.exe`（与 xlang.exe 同在 `target\release\`）：把 `.x` 脚本经 AST → LLVM IR（inkwell）→ 目标文件 → 链接器直接产出独立 `.exe`，运行不再需要解释器。

```
xc.exe script.x                 # 编译为 out.exe
xc.exe script.x -o my.exe       # 指定输出名
set XC_LD=gcc                   # 可选：覆盖链接器（默认 gcc）
```

链接阶段默认附加 `-lgdi32 -lws2_32`（GUI 与网络内建需要）。

**覆盖范围与已知差异**（与解释器对照）：

- 已支持：类型系统 / 控制流 / 类与继承 / 闭包与高阶函数（map / filter / reduce）/ dict / try / net_* / dl_* / win_* 等大部分内建。
- 部分内建（如 `http_server`）与个别解释器动态行为以解释器为准；遇到「函数不存在」类报错即该特性尚未接入 codegen 后端，回退用 `xlang.exe run` 执行。
- 编译报错含脚本级定位（ariadne 格式），与 `--typecheck` 输出风格一致。

> **验证脚本是否可编译**：直接 `xc.exe script.x -o test_out.exe` 试编一次；纯解释器路径（`std` 库函数调用）在两侧行为一致。

-----------------------------

## 20. 版本信息

当前版本：**xlang 0.4.1**

```XLang
print(version());   // 输出版本号
xlang.exe --version
```

---

### 附：完整关键字表

`let` `const` `fn` `if` `else` `elif` `while` `for` `in` `from` `to` `return` `break` `continue` `throw` `try` `catch` `true` `false` `import` `class` `static` `and` `or` `unsafe` `self` `super` `own` `move` `ref` `mut_ref` `arena` `scope` `weak` `gen` `new` `match` `null` `yield` `..`（区间）
