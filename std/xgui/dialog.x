// dialog.x —— 通用对话框（消息框/输入框/文件对话框/颜色选择）
// msgbox 走 MessageBoxW；其余经 PowerShell STA（-EncodedCommand 传 UTF-16LE base64，
// 无引号进命令行，绕开 cmd /C 的引号剥离；中文安全），取消/失败返回 ""
// 注意：函数值不是一等公民，事件分发需在用户循环里自行处理

// 消息框（flags：0 仅确定 / 4 是否 / 32 问号图标 / 48 感叹号 / 16 错误；返回值 1确定 6是 7否）
fn msgbox(parent, title, text, flags) {
    win_flush(parent);
    dl_call(std.xgui.api_sym("MessageBoxW"), [parent, dl_wstr(text), dl_wstr(title), flags])
}

// 内部：PS 单引号转义（' -> ''）
fn _ps_q(s) {
    import std.re;
    std.re.replace(s, "'", "''")
}

// 内部：美元符（XLang 字符串里 $ 是插值前缀，PS 变量一律用此函数拼接）
fn _d() {
    chr(36)
}

// 内部：3 字节 -> 4 个 base64 字符（标准字母表）
fn _ps_g3(b1, b2, b3) {
    let tab = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    substr(tab, to_int(b1 / 4), 1) + substr(tab, (b1 % 4) * 16 + to_int(b2 / 16), 1)
        + substr(tab, (b2 % 16) * 4 + to_int(b3 / 64), 1) + substr(tab, b3 % 64, 1)
}

// 内部：执行 PowerShell 代码（UTF-16LE + base64 -> -EncodedCommand），返回 stdout+stderr
// 注意：不落地含 NUL 的字节串——codegen 字符串是 NUL 结尾 C 串，chr(0) 拼接会被 strlen 截断；
// 直接对命令串做 UTF-16LE 虚拟字节流、按 3 字节分组现算 base64（全程纯 ASCII）
fn _ps_run(code) {
    import std.base64;
    // 关闭 PS 进度流防 CLIXML 噪音；输出编码设 UTF-8，中文（路径/标题）回传不乱码
    let code2 = std.xgui._d() + "ProgressPreference='SilentlyContinue';[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;" + code;
    let out = "";
    let n = len(code2);
    let i = 0;
    let b1 = 0; let b2 = 0; let b3 = 0; let cnt = 0;
    while i < n {
        let c = substr(code2, i, 1);
        if c == "" {
            break;
        }
        let cp = ord(c);
        // 每字符产出两个字节：低字节、高字节（UTF-16LE）
        let lo = cp % 256;
        let hi = to_int(cp / 256);
        // 低字节入组
        if cnt == 0 { b1 = lo; cnt = 1; }
        elif cnt == 1 { b2 = lo; cnt = 2; }
        else {
            b3 = lo; cnt = 0;
            out = out + std.xgui._ps_g3(b1, b2, b3);
        }
        // 高字节入组
        if cnt == 0 { b1 = hi; cnt = 1; }
        elif cnt == 1 { b2 = hi; cnt = 2; }
        else {
            b3 = hi; cnt = 0;
            out = out + std.xgui._ps_g3(b1, b2, b3);
        }
        i = i + 1;
    }
    // 收尾补齐（补 = 填充）
    if cnt == 1 {
        out = out + std.xgui._ps_g3(b1, 0, 0);
        out = substr(out, 0, len(out) - 2) + "==";
    }
    if cnt == 2 {
        out = out + std.xgui._ps_g3(b1, b2, 0);
        out = substr(out, 0, len(out) - 1) + "=";
    }
    os::exec("powershell -NoProfile -STA -WindowStyle Hidden -EncodedCommand " + out)
}

// 输入框（PowerShell VisualBasic InputBox；parent 仅语义占位，取消返回 ""）
fn inputbox(parent, title, prompt, default) {
    let code = "Add-Type -AssemblyName Microsoft.VisualBasic; Write-Output ('[[XLI]]' + [Microsoft.VisualBasic.Interaction]::InputBox('"
        + std.xgui._ps_q(prompt) + "','" + std.xgui._ps_q(title) + "','" + std.xgui._ps_q(default) + "') + '[[/XLI]]')";
    std.xgui._ps_x(std.xgui._ps_run(code), "XLI")
}

// 内部：从 PS 输出中只取 tag 标记之间的内容，滤掉 shell 扩展等 stderr 噪音（2>&1 合并混入）
fn _ps_x(raw, tag) {
    let ot = "[[" + tag + "]]";
    let ct = "[[/" + tag + "]]";
    let a = index_of(raw, ot);
    if a < 0 {
        return "";
    }
    let b = index_of(raw, ct);
    if b < a {
        return "";
    }
    std.xgui._trim(substr(raw, a + len(ot), b - a - len(ot)))
}

// 打开文件对话框（filter 形如 "文本|*.txt|所有文件|*.*"），取消返回 ""
fn open_file(title, filter) {
    let d = std.xgui._d();
    let code = "Add-Type -AssemblyName System.Windows.Forms; " + d + "f=New-Object System.Windows.Forms.OpenFileDialog; " + d + "f.Title='"
        + std.xgui._ps_q(title) + "'; " + d + "f.Filter='" + std.xgui._ps_q(filter)
        + "'; if(" + d + "f.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK){Write-Output ('[[XLF]]' + " + d + "f.FileName + '[[/XLF]]')}";
    std.xgui._ps_x(std.xgui._ps_run(code), "XLF")
}

// 保存文件对话框（同 filter 格式），取消返回 ""
fn save_file(title, filter) {
    let d = std.xgui._d();
    let code = "Add-Type -AssemblyName System.Windows.Forms; " + d + "f=New-Object System.Windows.Forms.SaveFileDialog; " + d + "f.Title='"
        + std.xgui._ps_q(title) + "'; " + d + "f.Filter='" + std.xgui._ps_q(filter)
        + "'; if(" + d + "f.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK){Write-Output ('[[XLF]]' + " + d + "f.FileName + '[[/XLF]]')}";
    std.xgui._ps_x(std.xgui._ps_run(code), "XLF")
}

// 颜色选择对话框，确定返回 [r,g,b]，取消返回 ""
fn pick_color() {
    let d = std.xgui._d();
    let code = "Add-Type -AssemblyName System.Windows.Forms; " + d + "c=New-Object System.Windows.Forms.ColorDialog; if(" + d + "c.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK){Write-Output ('[[XLF]]' + " + d + "c.Color.R.ToString()+','+" + d + "c.Color.G.ToString()+','+" + d + "c.Color.B.ToString() + '[[/XLF]]')}";
    let out = std.xgui._ps_x(std.xgui._ps_run(code), "XLF");
    if out == "" {
        return "";
    }
    let parts = split_str(out, ",");
    [to_int(parts[0]), to_int(parts[1]), to_int(parts[2])]
}
