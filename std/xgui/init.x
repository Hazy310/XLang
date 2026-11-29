// init.x —— xgui 模块入口（目录模块要求 init.x 存在且最先加载）
// 放跨文件共享的内部辅助；控件按功能分文件：core/text/widgets/lists/win/menu/dialog/event
// 依赖内置：win_create / win_next / win_wbuf（窗口与事件）；控件全 dl_* 调 Win32 系统预定义类
// 注意：模块内函数互调必须全路径 std.xgui.xxx

// 内部：取 user32 导出函数地址
fn api_sym(name) {
    let u = dl_open("user32.dll");
    dl_sym(u, name)
}

// 内部：去两端空白（处理子进程输出用）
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
