// sqlite.x —— SQLite 访问（std 根目录模块）
// 用法：import std.sqlite;
//   std.sqlite.query(db, sql)  -> 行数组（每行为 dict，键为列名；空结果 []）
//   std.sqlite.exec(db, sql)   -> 执行（建表/增删改），返回原始输出（成功为空）
//   std.sqlite.tables(db)      -> 表名数组
//   std.sqlite.columns(db, t)  -> 表的列信息（PRAGMA table_info 的 dict 数组）
//   std.sqlite.count(db, t)    -> 表行数
// 依赖：系统 sqlite3.exe（PATH 可达）
// 实现：os::exec_stdin 把 db 打开（.open）与 SQL 经 stdin 送入 sqlite3 CLI，
//       全程不含引号/重定向，绕开 cmd /C 的引号剥离问题；查询用 .mode json 输出

// 内部：送一段点命令+SQL 给 sqlite3，返回输出（stdout+stderr）
fn _run(db, prelude, sql) {
    let input = ".open " + db + "\n" + prelude + sql + "\n";
    os::exec_stdin("sqlite3 -batch", input)
}

// 执行查询 -> 行数组（dict，键为列名）
fn query(db, sql) {
    import std.json;
    let out = std.sqlite._trim(std.sqlite._run(db, ".mode json\n", sql));
    if out == "" {
        return [];
    }
    std.json.parse(out)
}

// 执行语句（建表/insert/update/delete），返回原始输出（一般成功为空）
fn exec(db, sql) {
    std.sqlite._run(db, "", sql)
}

// 内部：去两端空白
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

// 数据库中的表名数组
fn tables(db) {
    let rows = std.sqlite.query(db, "SELECT name FROM sqlite_master WHERE type='table' ORDER BY name");
    let out = [];
    let i = 0;
    while i < len(rows) {
        out = out + [rows[i]["name"]];
        i = i + 1;
    }
    out
}

// 表的列信息（PRAGMA table_info：cid/name/type/notnull/dflt_value/pk）
fn columns(db, table) {
    std.sqlite.query(db, "PRAGMA table_info(" + table + ")")
}

// 行数
fn count(db, table) {
    let rows = std.sqlite.query(db, "SELECT COUNT(*) AS n FROM " + table);
    if len(rows) > 0 {
        return rows[0]["n"];
    }
    0
}
