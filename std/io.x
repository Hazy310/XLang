// io.x —— 终端 IO / 无阻塞键入（std 根目录模块）
// 用法：import std.io;
//   std.io.kbhit()            // 是否有按键（1/0），非阻塞
//   std.io.getch()            // 读一个原始键码（阻塞）
//   std.io.read_key()         // 非阻塞读一个规范化按键：-1无键
//                             //   1=左 2=右 3=上 4=下 5=空格 6=回车 7=Esc 8=q
//                             //   其余返回原始 ASCII 码
//   std.io.write(s)           // 输出字符串，不带换行
//   std.io.writeln(s)         // 输出字符串，带换行
//   std.io.cls()              // 清屏
//   std.io.sleep_ms(ms)       // 毫秒级休眠（不占 CPU）
//   std.io.gotoxy(x, y)       // 光标定位（0 起），配合局部重绘避免整屏 cls 闪烁
//   std.io.read_line(prompt)  // 带提示的行输入
// 首次调用任意键函数时自动加载 ucrtbase.dll / kernel32.dll

let ucrt = 0;
let kernel = 0;
let p_kbhit = 0;
let p_getch = 0;

// 惰性加载 DLL 与函数指针（模块级状态只初始化一次）
fn ensure_libs() {
    if std.io.ucrt == 0 {
        std.io.ucrt = dl_open("ucrtbase.dll");
        std.io.p_kbhit = dl_sym(std.io.ucrt, "_kbhit");
        std.io.p_getch = dl_sym(std.io.ucrt, "_getch");
    }
    if std.io.kernel == 0 {
        std.io.kernel = dl_open("kernel32.dll");
    }
}

// 是否有按键等待（非阻塞）
fn kbhit() {
    std.io.ensure_libs();
    return dl_call(std.io.p_kbhit, []);
}

// 读一个原始键码（阻塞直到有键）
fn getch() {
    std.io.ensure_libs();
    return dl_call(std.io.p_getch, []);
}

// 非阻塞读一个规范化按键；无键返回 -1
// 1=左(a/←) 2=右(d/→) 3=上(w/↑) 4=下(s/↓) 5=空格 6=回车 7=Esc 8=q，其余原码
fn read_key() {
    std.io.ensure_libs();
    if dl_call(std.io.p_kbhit, []) == 0 {
        return -1;
    }
    let key = dl_call(std.io.p_getch, []);
    if key == 224 {
        // 方向键扩展码：75← 77→ 72↑ 80↓
        let k2 = dl_call(std.io.p_getch, []);
        if k2 == 75 {
            return 1;
        }
        if k2 == 77 {
            return 2;
        }
        if k2 == 72 {
            return 3;
        }
        if k2 == 80 {
            return 4;
        }
        return 0;
    }
    if key == 97 or key == 65 {
        return 1;
    }
    if key == 100 or key == 68 {
        return 2;
    }
    if key == 119 or key == 87 {
        return 3;
    }
    if key == 115 or key == 83 {
        return 4;
    }
    if key == 32 {
        return 5;
    }
    if key == 13 {
        return 6;
    }
    if key == 27 {
        return 7;
    }
    if key == 113 or key == 81 {
        return 8;
    }
    return key;
}

// 输出字符串，不带换行
fn write(s) {
    printnw(s);
}

// 输出字符串，带换行
fn writeln(s) {
    print(s);
}

// 清屏
fn cls() {
    os.system("cls");
}

// 毫秒级休眠（kernel32.Sleep，不占 CPU）
fn sleep_ms(ms) {
    std.io.ensure_libs();
    let p = dl_sym(std.io.kernel, "Sleep");
    dl_call(p, [ms]);
}

// 光标定位到 (x, y)（0 起）——配合局部重绘，避免整屏 cls 闪烁
fn gotoxy(x, y) {
    std.io.ensure_libs();
    let h = dl_sym(std.io.kernel, "GetStdHandle");
    let sp = dl_sym(std.io.kernel, "SetConsoleCursorPosition");
    let con = dl_call(h, [-11]);
    // COORD：Y 在高 16 位、X 在低 16 位（xlang 无 <<，用乘法拼）
    let coord = y * 65536 + x;
    dl_call(sp, [con, coord]);
}

// 带提示的行输入
fn read_line(prompt) {
    std.io.write(prompt);
    return input();
}
