// xc.exe —— XLang 编译器（薄壳）：调用 lib 的完整 AST codegen 后端
// 架构：AST → LLVM IR(inkwell) → object → ld → .exe
use std::env;
use std::process::Command;

fn rm(p: &str) { let _ = std::fs::remove_file(p); }

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        eprintln!("用法: xc <input.x> [-o out.exe]");
        eprintln!("环境变量 XC_LD 可覆盖链接器（默认 gcc）");
        std::process::exit(1);
    }
    let exe_path = if args.len() >= 4 && args[2] == "-o" { args[3].clone() } else { "out.exe".to_string() };
    let obj_path = if args.len() >= 4 && args[2] == "-o" { format!("{}.o", &args[3]) } else { "out.o".to_string() };
    let src = match xlang::read_source_to_string(&args[1]) {
        Ok(s) => s,
        Err(e) => { rm(&exe_path); eprintln!("读取失败: {}", e); std::process::exit(1); }
    };
    let obj = match std::panic::catch_unwind(|| xlang::codegen::compile(&src)) {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => { rm(&exe_path); eprintln!("代码生成错误: {}", e); std::process::exit(1); }
        Err(p) => {
            let msg = p.downcast_ref::<xlang::ScriptError>()
                .map(|s| format!("脚本错误: {}", s.msg))
                .unwrap_or_else(|| "未知 panic".to_string());
            rm(&exe_path); eprintln!("编译崩溃: {}", msg); std::process::exit(1);
        }
    };
    std::fs::write(&obj_path, &obj).unwrap();
    let gcc = env::var("XC_LD").unwrap_or_else(|_| "gcc".to_string());
    let st = Command::new(&gcc).arg(&obj_path).arg("-o").arg(&exe_path).arg("-lgdi32").arg("-lws2_32").status();
    match st {
        Ok(s) if s.success() => { eprintln!("编译成功: {}", exe_path); std::fs::remove_file(&obj_path).ok(); }
        Ok(_) => { rm(&exe_path); std::fs::remove_file(&obj_path).ok(); eprintln!("链接失败"); std::process::exit(1); }
        Err(e) => { rm(&exe_path); std::fs::remove_file(&obj_path).ok(); eprintln!("无法调用链接器 {}: {}", gcc, e); std::process::exit(1); }
    }
}
