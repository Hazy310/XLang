// xlang 命令行入口。解释器核心（词法/AST/Value/解释执行/内置函数）见 src/lib.rs。
fn main() -> Result<(), Box<dyn std::error::Error>> {
    xlang::xlang_main()
}
