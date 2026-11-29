// log.x —— 日志（std 根目录模块）
// 用法：import std.log;
//   std.log.set_level(lv)          // 0=debug 1=info 2=warn 3=error，默认 1
//   std.log.set_file(path)         // 之后日志同时追加写入文件
//   std.log.reset_file(path)       // 覆盖模式：先清空文件再写
//   std.log.clear_log()            // 清空当前日志文件内容
//   std.log.close_log()            // 停止写入文件（仍打印到终端）
//   std.log.debug/info/warn/error(msg)
// 级别低于当前设置的日志不输出

let level = 1;
let logfile = "";

fn set_level(lv) {
    std.log.level = lv;
}

// 追加模式：日志同时写入文件（文件不存在则创建，存在则追加）
fn set_file(path) {
    std.log.logfile = path;
}

// 覆盖模式：先清空文件，再开始写入
fn reset_file(path) {
    write_file(path, "");
    std.log.logfile = path;
}

// 清空当前日志文件内容
fn clear_log() {
    if std.log.logfile != "" {
        write_file(std.log.logfile, "");
    }
}

// 停止写入文件（终端打印不受影响）
fn close_log() {
    std.log.logfile = "";
}

fn out(lvname, lvnum, msg) {
    if lvnum >= std.log.level {
        let line = "[" + lvname + "] " + msg;
        print(line);
        if std.log.logfile != "" {
            append_file(std.log.logfile, line + "\n");
        }
    }
}

fn debug(msg) { std.log.out("DEBUG", 0, msg); }
fn info(msg)  { std.log.out("INFO", 1, msg); }
fn warn(msg)  { std.log.out("WARN", 2, msg); }
fn error(msg) { std.log.out("ERROR", 3, msg); }
