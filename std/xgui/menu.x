// menu.x —— 窗口菜单栏
// items 为 [顶层文本, [子项...]] 数组；子项 "-" 为分隔符
// 子项 ID = (顶层序号+1)*10 + 子项序号（文件=10：新建11/打开12/退出13...）
// 菜单点击经 WM_COMMAND 进入 win_next 事件队列，ev["type"]=="click"、ev["ctrl"]==子项 ID

fn menu(parent, items) {
    let u2 = dl_open("user32.dll");
    let ap = dl_sym(u2, "AppendMenuW");
    let cm = dl_sym(u2, "CreatePopupMenu");
    let hmenu = dl_call(dl_sym(u2, "CreateMenu"), []);
    let n = len(items);
    let i = 0;
    while i < n {
        let pair = items[i];
        let hpop = dl_call(cm, []);
        let subs = pair[1];
        let m = len(subs);
        let j = 0;
        while j < m {
            let sl = subs[j];
            if sl == "-" {
                // MF_SEPARATOR=0x800
                dl_call(ap, [hpop, 2048, 0, 0]);
            } else {
                // MF_STRING=0
                dl_call(ap, [hpop, 0, (i + 1) * 10 + j + 1, dl_wstr(sl)]);
            }
            j = j + 1;
        }
        // MF_POPUP=0x10
        dl_call(ap, [hmenu, 16, hpop, dl_wstr(pair[0])]);
        i = i + 1;
    }
    dl_call(dl_sym(u2, "SetMenu"), [parent, hmenu]);
    hmenu
}
