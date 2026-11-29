// event.x —— 事件循环
// 说明：XLang 函数值不是一等公民（无法存 dict 再调用），事件分发必须在用户循环里完成：
//   let go = 1;
//   while go == 1 {
//       let ev = std.xgui.next(hwnd);
//       if ev["type"] == "close" { go = 0; }
//       elif ev["ctrl"] == 101 { std.xgui.quit(hwnd); }   // 退出按钮
//   }
//
// 闪退警告：处理器里关窗必须用 std.xgui.quit(hwnd)（异步 PostMessage WM_CLOSE），
// 绝不能在泵循环运行期间调用 std.xgui.close(hwnd)（同步 DestroyWindow）——
// 窗口销毁后 win_next 对死句柄永久阻塞，程序卡死，被强杀时连带宿主控制台
// （cmd / powershell 窗口）一起关闭，表现为整窗闪退。
//
// 本文件提供最常用的"泵到关窗为止"与"取走并丢弃全部待处理事件"

// 泵事件直到窗口关闭（忽略所有点击事件）；配合后台任务时用它收尾
fn run(hwnd) {
    let go = 1;
    while go == 1 {
        let ev = win_next(hwnd);
        if ev["type"] == "close" {
            go = 0;
        }
    }
}

// 持久化绘制主循环：泵事件，收到 "paint"（WM_PAINT）时调用 redraw(win) 重放全部绘制。
// redraw 是"匿名函数字面量"（XLang 命名函数不能当值传递），形如：
//   std.xgui.loop(win, fn(w) { std.xgui.brush_rect(w, 10, 10, 120, 60, 0, 128, 255); });
// 窗口被遮挡/移动/缩放后系统会重新要求绘制，此循环会自动重画，绘制内容不会丢失。
// 退出：收到 "close" 事件即返回。
fn loop(win, redraw) {
    redraw(win);
    let go = 1;
    while go == 1 {
        let ev = win_next(win);
        if ev["type"] == "close" {
            go = 0;
        } elif ev["type"] == "paint" {
            redraw(win);
        }
    }
}

// 同上，但额外把每次点击事件（ctrl 为控件ID）交给 on_click(win, ctrl) 处理
// redraw / on_click 同样必须是匿名函数字面量 fn(...){...}
fn loop_click(win, redraw, on_click) {
    redraw(win);
    let go = 1;
    while go == 1 {
        let ev = win_next(win);
        if ev["type"] == "close" {
            go = 0;
        } elif ev["type"] == "paint" {
            redraw(win);
        } else {
            on_click(win, ev["ctrl"]);
        }
    }
}

// 清空窗口待处理事件队列（防非模态操作后残留点击连锁触发）
fn flush(hwnd) {
    win_flush(hwnd)
}
