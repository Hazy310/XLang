// LLVM 后端（阶段1：核心子集，基于 lib 的完整 AST）
// 动态值统一为 XVal 结构体 { i32 tag, i64 i, f64 f, i8* p }。tag: 0=int 1=float 2=str 3=bool
// 复杂节点（class/dict/闭包/import/arena 等）返回"暂不支持"，下一阶段补齐。
use crate::{Expr, Stmt, Op, Tokenizer, Parser, interner, Value, MatchPat, Func};
use inkwell::context::Context;
use inkwell::builder::Builder;
use inkwell::targets::{Target, TargetTriple, CodeModel, RelocMode, FileType, InitializationConfig};
use inkwell::OptimizationLevel;
use inkwell::values::{BasicValueEnum, PointerValue, FunctionValue, IntValue, FloatValue};
use inkwell::types::StructType;
use inkwell::IntPredicate;
use inkwell::FloatPredicate;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const T_INT: i64 = 0;
const T_FLOAT: i64 = 1;
const T_STR: i64 = 2;
const T_BOOL: i64 = 3;
const T_ARRAY: i64 = 4;
const T_INSTANCE: i64 = 5;
const T_DICT: i64 = 6;
const T_RANGE: i64 = 7;
const T_PTR: i64 = 8;
const T_CLOSURE: i64 = 9;
const T_GENERATOR: i64 = 10;
const T_NULL: i64 = 11;
const T_INT64: i64 = 12;

// map/reduce/filter 回调：静态 lambda（直调）或运行时闭包对象（变量/具名函数传递，间接调用）
enum Cb<'ctx> {
    Static(inkwell::values::FunctionValue<'ctx>, Vec<(String, inkwell::values::PointerValue<'ctx>)>),
    Dyn(inkwell::values::PointerValue<'ctx>),
}

#[derive(Clone)]
struct ClassInfo {
    fields: Vec<String>,
    methods: HashMap<String, crate::Func>,
    ctor: Option<crate::Func>,
    superclass: Option<String>,
}

// 生成器注册信息：分段状态机（对标解释器平铺 yield 的 GeneratorData）
#[derive(Clone)]
struct GenReg {
    seg_base: usize,    // 首个分段的全局分段号
    seg_count: usize,   // 分段数 = yield 数 + 1
    params: Vec<String>,
    slots: Vec<String>, // 帧槽位名：参数在前，其后为函数体内所有 let/const 变量
}

// 函数体内是否含 return（含嵌套块；会破坏分段函数的 void 返回约定）
fn body_has_return(stmts: &[crate::Stmt]) -> bool {
    stmts.iter().any(|s| match s {
        crate::Stmt::Return(..) => true,
        crate::Stmt::If(_, t, el, els, _) => {
            body_has_return(t) || el.iter().any(|(_, b)| body_has_return(b)) || body_has_return(els)
        }
        crate::Stmt::While(_, b, _) | crate::Stmt::For(_, _, _, b, _) => body_has_return(b),
        crate::Stmt::UnsafeBlock(b, _) | crate::Stmt::Scope(b, _) | crate::Stmt::TideBlock(b, _) => body_has_return(b),
        crate::Stmt::Try { body, handler, .. } => body_has_return(body) || body_has_return(handler),
        _ => false,
    })
}

// 收集生成器帧槽位：递归函数体内所有 let/const 变量名（跨 yield 持久化）
fn collect_gen_slots(stmts: &[crate::Stmt], slots: &mut Vec<String>, seen: &mut std::collections::HashSet<String>) {
    for s in stmts {
        match s {
            crate::Stmt::Let(id, _, _) | crate::Stmt::Const(id, _, _) => {
                let n = interner().lookup(*id);
                if !seen.contains(&n) { seen.insert(n.clone()); slots.push(n); }
            }
            crate::Stmt::If(_, t, el, els, _) => {
                collect_gen_slots(t, slots, seen);
                for (_, b) in el { collect_gen_slots(b, slots, seen); }
                collect_gen_slots(els, slots, seen);
            }
            crate::Stmt::While(_, b, _) | crate::Stmt::For(_, _, _, b, _) => collect_gen_slots(b, slots, seen),
            crate::Stmt::UnsafeBlock(b, _) | crate::Stmt::Scope(b, _) | crate::Stmt::TideBlock(b, _) => collect_gen_slots(b, slots, seen),
            crate::Stmt::Try { body, handler, .. } => {
                collect_gen_slots(body, slots, seen);
                collect_gen_slots(handler, slots, seen);
            }
            _ => {}
        }
    }
}

pub fn compile(src: &str) -> Result<Vec<u8>, String> {
    let t = Tokenizer::new(src);
    let mut p = Parser::new(t);
    let ast = p.parse_program();

    let ctx = Context::create();
    let builder = ctx.create_builder();
    let module = ctx.create_module("xlang_main");

    let printf_ty = ctx.i32_type().fn_type(
        &[ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into()], true,
    );
    let printf = module.add_function("printf", printf_ty, None);
    let malloc_ty = ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).fn_type(&[ctx.i64_type().into()], false);
    let malloc = module.add_function("malloc", malloc_ty, None);
    let strlen_ty = ctx.i64_type().fn_type(&[ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into()], false);
    let strlen = module.add_function("strlen", strlen_ty, None);
    let memcpy_ty = ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).fn_type(
        &[ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(),
          ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(),
          ctx.i64_type().into()], false);
    let memcpy = module.add_function("memcpy", memcpy_ty, None);
    let strcmp_ty = ctx.i32_type().fn_type(
        &[ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(),
          ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into()], false);
    let strcmp = module.add_function("strcmp", strcmp_ty, None);
    let exit_ty = ctx.void_type().fn_type(&[ctx.i32_type().into()], false);
    let exit = module.add_function("exit", exit_ty, None);
    let strstr_ty = ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).fn_type(
        &[ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(),
          ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into()], false);
    let strstr = module.add_function("strstr", strstr_ty, None);
    let memcmp_ty = ctx.i32_type().fn_type(
        &[ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(),
          ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(),
          ctx.i64_type().into()], false);
    let memcmp = module.add_function("memcmp", memcmp_ty, None);
    let snprintf_ty = ctx.i32_type().fn_type(
        &[ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(),
          ctx.i64_type().into(),
          ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into()], true);
    let snprintf = module.add_function("snprintf", snprintf_ty, None);
    let fabs_ty = ctx.f64_type().fn_type(&[ctx.f64_type().into()], false);
    let fabs = module.add_function("fabs", fabs_ty, None);
    let getchar_ty = ctx.i32_type().fn_type(&[], false);
    let getchar = module.add_function("getchar", getchar_ty, None);
    let strtoll_ty = ctx.i64_type().fn_type(&[ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(), ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).ptr_type(inkwell::AddressSpace::from(0)).into(), ctx.i32_type().into()], false);
    let strtoll = module.add_function("strtoll", strtoll_ty, None);
    let strtod_ty = ctx.f64_type().fn_type(&[ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(), ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).ptr_type(inkwell::AddressSpace::from(0)).into()], false);
    let strtod = module.add_function("strtod", strtod_ty, None);
    let gsf_ty = ctx.void_type().fn_type(&[ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into()], false);
    let gsf = module.add_function("GetSystemTimeAsFileTime", gsf_ty, None);
    // ===== dl_* 与 os::* 系统内建所需 extern（MinGW 链接 kernel32/msvcrt）=====
    let i8pt = ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
    let u16pt = ctx.i16_type().ptr_type(inkwell::AddressSpace::from(0));
    let i32t_ = ctx.i32_type();
    let i64t_ = ctx.i64_type();
    // WinAPI（kernel32）
    let mb2wc = module.add_function("MultiByteToWideChar", i32t_.fn_type(&[i32t_.into(), i32t_.into(), i8pt.into(), i32t_.into(), u16pt.into(), i32t_.into()], false), None);
    let _ = mb2wc;
    let w2mb = module.add_function("WideCharToMultiByte", i32t_.fn_type(&[i32t_.into(), i32t_.into(), u16pt.into(), i32t_.into(), i8pt.into(), i32t_.into(), i8pt.into(), i8pt.into()], false), None);
    let _ = w2mb;
    let _ = module.add_function("LoadLibraryW", i8pt.fn_type(&[u16pt.into()], false), None);
    let _ = module.add_function("GetProcAddress", i8pt.fn_type(&[i8pt.into(), i8pt.into()], false), None);
    let _ = module.add_function("GetFileAttributesW", i32t_.fn_type(&[u16pt.into()], false), None);
    let _ = module.add_function("GetFileAttributesExW", i32t_.fn_type(&[u16pt.into(), i32t_.into(), i8pt.into()], false), None);
    let _ = module.add_function("GetFullPathNameW", i32t_.fn_type(&[u16pt.into(), i32t_.into(), u16pt.into(), i8pt.into()], false), None);
    let _ = module.add_function("GetCurrentDirectoryW", i32t_.fn_type(&[i32t_.into(), u16pt.into()], false), None);
    let _ = module.add_function("SetCurrentDirectoryW", i32t_.fn_type(&[u16pt.into()], false), None);
    let _ = module.add_function("CreateDirectoryW", i32t_.fn_type(&[u16pt.into(), i8pt.into()], false), None);
    let _ = module.add_function("RemoveDirectoryW", i32t_.fn_type(&[u16pt.into()], false), None);
    let _ = module.add_function("DeleteFileW", i32t_.fn_type(&[u16pt.into()], false), None);
    let _ = module.add_function("MoveFileW", i32t_.fn_type(&[u16pt.into(), u16pt.into()], false), None);
    let _ = module.add_function("FindFirstFileW", i8pt.fn_type(&[u16pt.into(), i8pt.into()], false), None);
    let _ = module.add_function("FindNextFileW", i32t_.fn_type(&[i8pt.into(), i8pt.into()], false), None);
    let _ = module.add_function("FindClose", i32t_.fn_type(&[i8pt.into()], false), None);
    let _ = module.add_function("SetEnvironmentVariableW", i32t_.fn_type(&[u16pt.into(), u16pt.into()], false), None);
    let _ = module.add_function("GetEnvironmentVariableW", i32t_.fn_type(&[u16pt.into(), u16pt.into(), i32t_.into()], false), None);
    // CRT（msvcrt）
    let _ = module.add_function("free", ctx.void_type().fn_type(&[i8pt.into()], false), None);
    let _ = module.add_function("qsort", ctx.void_type().fn_type(&[i8pt.into(), i64t_.into(), i64t_.into(), i8pt.into()], false), None);
    let _ = module.add_function("system", i32t_.fn_type(&[i8pt.into()], false), None);
    let _ = module.add_function("_popen", i8pt.fn_type(&[i8pt.into(), i8pt.into()], false), None);
    let _ = module.add_function("_pclose", i32t_.fn_type(&[i8pt.into()], false), None);
    let _ = module.add_function("fread", i64t_.fn_type(&[i8pt.into(), i64t_.into(), i64t_.into(), i8pt.into()], false), None);
    let _ = module.add_function("fwrite", i64t_.fn_type(&[i8pt.into(), i64t_.into(), i64t_.into(), i8pt.into()], false), None);
    let _ = module.add_function("fopen", i8pt.fn_type(&[i8pt.into(), i8pt.into()], false), None);
    let _ = module.add_function("fclose", i32t_.fn_type(&[i8pt.into()], false), None);
    let _ = module.add_function("remove", i32t_.fn_type(&[i8pt.into()], false), None);
    let _ = module.add_function("getenv", i8pt.fn_type(&[i8pt.into()], false), None);
    // ===== win_* GUI 运行时 extern（对标解释器 win_create/win_next 的 Win32 依赖）=====
    let _ = module.add_function("GetModuleHandleW", i8pt.fn_type(&[i8pt.into()], false), None);
    let _ = module.add_function("RegisterClassW", i32t_.fn_type(&[i8pt.into()], false), None);
    let _ = module.add_function("CreateWindowExW", i8pt.fn_type(&[i32t_.into(), i8pt.into(), i8pt.into(), i32t_.into(), i32t_.into(), i32t_.into(), i32t_.into(), i32t_.into(), i8pt.into(), i8pt.into(), i8pt.into(), i8pt.into()], false), None);
    let _ = module.add_function("DefWindowProcW", i64t_.fn_type(&[i8pt.into(), i32t_.into(), i64t_.into(), i64t_.into()], false), None);
    let _ = module.add_function("GetMessageW", i32t_.fn_type(&[i8pt.into(), i8pt.into(), i32t_.into(), i32t_.into()], false), None);
    let _ = module.add_function("TranslateMessage", i32t_.fn_type(&[i8pt.into()], false), None);
    let _ = module.add_function("DispatchMessageW", i64t_.fn_type(&[i8pt.into()], false), None);
    let _ = module.add_function("GetDlgItem", i8pt.fn_type(&[i8pt.into(), i32t_.into()], false), None);
    let _ = module.add_function("GetClassNameW", i32t_.fn_type(&[i8pt.into(), i8pt.into(), i32t_.into()], false), None);
    let _ = module.add_function("CreateSolidBrush", i8pt.fn_type(&[i32t_.into()], false), None);
    let _ = module.add_function("GetLastError", i32t_.fn_type(&[], false), None);
    let _ = module.add_function("CreatePipe", i32t_.fn_type(&[i8pt.into(), i8pt.into(), i8pt.into(), i32t_.into()], false), None);
    let _ = module.add_function("SetHandleInformation", i32t_.fn_type(&[i8pt.into(), i32t_.into(), i32t_.into()], false), None);
    let _ = module.add_function("CreateProcessA", i32t_.fn_type(&[i8pt.into(), i8pt.into(), i8pt.into(), i8pt.into(), i32t_.into(), i32t_.into(), i8pt.into(), i8pt.into(), i8pt.into(), i8pt.into()], false), None);
    let _ = module.add_function("ReadFile", i32t_.fn_type(&[i8pt.into(), i8pt.into(), i32t_.into(), i8pt.into(), i8pt.into()], false), None);
    let _ = module.add_function("CloseHandle", i32t_.fn_type(&[i8pt.into()], false), None);
    let _ = module.add_function("SetConsoleOutputCP", i32t_.fn_type(&[i32t_.into()], false), None);
    let _ = module.add_function("SetConsoleCP", i32t_.fn_type(&[i32t_.into()], false), None);
    let _ = module.add_function("wcscmp", i32t_.fn_type(&[u16pt.into(), u16pt.into()], false), None);
    let _ = module.add_function("calloc", i8pt.fn_type(&[i64t_.into(), i64t_.into()], false), None);
    // ===== net_* 网络内建所需 extern（ws2_32 + msvcrt）=====
    let _ = module.add_function("WSAStartup", i32t_.fn_type(&[ctx.i16_type().into(), i8pt.into()], false), None);    let _ = module.add_function("socket", i64t_.fn_type(&[i32t_.into(), i32t_.into(), i32t_.into()], false), None);
    let _ = module.add_function("closesocket", i32t_.fn_type(&[i64t_.into()], false), None);
    let _ = module.add_function("connect", i32t_.fn_type(&[i64t_.into(), i8pt.into(), i32t_.into()], false), None);
    let _ = module.add_function("send", i32t_.fn_type(&[i64t_.into(), i8pt.into(), i32t_.into(), i32t_.into()], false), None);
    let _ = module.add_function("recv", i32t_.fn_type(&[i64t_.into(), i8pt.into(), i32t_.into(), i32t_.into()], false), None);
    let _ = module.add_function("bind", i32t_.fn_type(&[i64t_.into(), i8pt.into(), i32t_.into()], false), None);
    let _ = module.add_function("listen", i32t_.fn_type(&[i64t_.into(), i32t_.into()], false), None);
    let _ = module.add_function("accept", i64t_.fn_type(&[i64t_.into(), i8pt.into(), i8pt.into()], false), None);
    let _ = module.add_function("setsockopt", i32t_.fn_type(&[i64t_.into(), i32t_.into(), i32t_.into(), i8pt.into(), i32t_.into()], false), None);
    let _ = module.add_function("getaddrinfo", i32t_.fn_type(&[i8pt.into(), i8pt.into(), i8pt.into(), i8pt.into()], false), None);
    let _ = module.add_function("freeaddrinfo", ctx.void_type().fn_type(&[i8pt.into()], false), None);
    let _ = module.add_function("inet_ntoa", i8pt.fn_type(&[i32t_.into()], false), None);
    let _ = module.add_function("htons", ctx.i16_type().fn_type(&[ctx.i16_type().into()], false), None);
    let _ = module.add_function("snprintf", i32t_.fn_type(&[i8pt.into(), i64t_.into(), i8pt.into(), i8pt.into()], true), None);
    let _ = module.add_function("atoi", i32t_.fn_type(&[i8pt.into()], false), None);
    let _ = module.add_function("strrchr", i8pt.fn_type(&[i8pt.into(), i32t_.into()], false), None);
    let _ = module.add_function("strstr", i8pt.fn_type(&[i8pt.into(), i8pt.into()], false), None);
    // ===== win_* 事件队列：hwnd/type/ctrl 平行数组 + 计数（对标解释器 WIN_EVENTS）=====
    let evh = module.add_global(ctx.i64_type().array_type(1024), Some(inkwell::AddressSpace::from(0)), "xwin_ev_h");
    evh.set_initializer(&ctx.i64_type().array_type(1024).const_zero());
    let evt = module.add_global(ctx.i32_type().array_type(1024), Some(inkwell::AddressSpace::from(0)), "xwin_ev_t");
    evt.set_initializer(&ctx.i32_type().array_type(1024).const_zero());
    let evc = module.add_global(ctx.i32_type().array_type(1024), Some(inkwell::AddressSpace::from(0)), "xwin_ev_c");
    evc.set_initializer(&ctx.i32_type().array_type(1024).const_zero());
    let evn = module.add_global(ctx.i64_type(), Some(inkwell::AddressSpace::from(0)), "xwin_ev_n");
    evn.set_initializer(&ctx.i64_type().const_int(0, false));
    let _ = i64t_;

    let xval_ty = ctx.struct_type(
        &[
            ctx.i32_type().into(),
            ctx.i64_type().into(),
            ctx.f64_type().into(),
            ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(),
        ],
        false,
    );

    // ===== 字典/数组深拷贝运行时（对标解释器 dict_deepcopy 递归语义）=====
    // __dcopy(XVal*)->XVal*：dict/array 递归深拷贝，其余值按位复制；
    // 字典条目 { key: i8*, val: XVal }，键指针共享（键不可变），值递归复制。
    let xval_pt = xval_ty.ptr_type(inkwell::AddressSpace::from(0));
    let i8pt = ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
    let i64t = ctx.i64_type();
    let dcopy = module.add_function("__dcopy", xval_pt.fn_type(&[xval_pt.into()], false), None);
    let dcopy_dict = module.add_function("__dcopy_dict", i8pt.fn_type(&[i8pt.into()], false), None);
    let dcopy_arr = module.add_function("__dcopy_arr", i8pt.fn_type(&[xval_pt.into(), i64t.into()], false), None);
    {
        let entry = ctx.append_basic_block(dcopy, "entry");
        builder.position_at_end(entry);
        let src = dcopy.get_nth_param(0).unwrap().into_pointer_value();
        let outr = builder.build_call(malloc, &[i64t.const_int(32, false).into()], "dco").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let out = builder.build_pointer_cast(outr, xval_pt, "dco2").unwrap();
        let tagp = builder.build_pointer_cast(src, ctx.i32_type().ptr_type(inkwell::AddressSpace::from(0)), "dct").unwrap();
        let tag = builder.build_load(ctx.i32_type(), tagp, "dct2").unwrap().into_int_value();
        let isd = builder.build_int_compare(IntPredicate::EQ, tag, ctx.i32_type().const_int(6, false), "dcd").unwrap();
        let isa = builder.build_int_compare(IntPredicate::EQ, tag, ctx.i32_type().const_int(4, false), "dca").unwrap();
        let dpath = ctx.append_basic_block(dcopy, "dcd");
        let apath = ctx.append_basic_block(dcopy, "dca2");
        let spath = ctx.append_basic_block(dcopy, "dcs");
        let dend = ctx.append_basic_block(dcopy, "dcz");
        let achk = ctx.append_basic_block(dcopy, "dcak");
        let _ = builder.build_conditional_branch(isd, dpath, achk);
        builder.position_at_end(achk);
        let _ = builder.build_conditional_branch(isa, apath, spath);
        // dict：递归复制字典缓冲
        builder.position_at_end(dpath);
        {
            let dp = builder.build_load(i8pt, builder.build_struct_gep(xval_ty, src, 3, "dcdp").unwrap(), "dcdp2").unwrap().into_pointer_value();
            let nd = builder.build_call(dcopy_dict, &[dp.into()], "dcdn").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
            let _ = builder.build_store(builder.build_struct_gep(xval_ty, out, 0, "dct3").unwrap(), ctx.i32_type().const_int(6, false));
            let _ = builder.build_store(builder.build_struct_gep(xval_ty, out, 1, "dci").unwrap(), i64t.const_int(0, false));
            let _ = builder.build_store(builder.build_struct_gep(xval_ty, out, 3, "dcp").unwrap(), nd);
            let _ = builder.build_unconditional_branch(dend);
        }
        // array：递归复制元素缓冲
        builder.position_at_end(apath);
        {
            let ap = builder.build_load(i8pt, builder.build_struct_gep(xval_ty, src, 3, "dcap").unwrap(), "dcap2").unwrap().into_pointer_value();
            let apx = builder.build_pointer_cast(ap, xval_pt, "dcap3").unwrap();
            let len = builder.build_load(i64t, builder.build_struct_gep(xval_ty, src, 1, "dcl").unwrap(), "dcl2").unwrap().into_int_value();
            let na = builder.build_call(dcopy_arr, &[apx.into(), len.into()], "dcn").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
            let _ = builder.build_store(builder.build_struct_gep(xval_ty, out, 0, "dct4").unwrap(), ctx.i32_type().const_int(4, false));
            let _ = builder.build_store(builder.build_struct_gep(xval_ty, out, 1, "dcl3").unwrap(), len);
            let _ = builder.build_store(builder.build_struct_gep(xval_ty, out, 3, "dcq").unwrap(), na);
            let _ = builder.build_unconditional_branch(dend);
        }
        // 标量：按位复制 32 字节
        builder.position_at_end(spath);
        {
            let _ = builder.build_call(memcpy, &[outr.into(), builder.build_pointer_cast(src, i8pt, "dcss").unwrap().into(), i64t.const_int(32, false).into()], "dcm");
            let _ = builder.build_unconditional_branch(dend);
        }
        builder.position_at_end(dend);
        let _ = builder.build_return(Some(&out));
    }
    {
        // __dcopy_dict(d: i8*) -> i8*：复制头 + 逐条目复制（键共享，值递归）
        let entry = ctx.append_basic_block(dcopy_dict, "entry");
        builder.position_at_end(entry);
        let d = dcopy_dict.get_nth_param(0).unwrap().into_pointer_value();
        let db = builder.build_pointer_cast(d, i64t.ptr_type(inkwell::AddressSpace::from(0)), "dcdb").unwrap();
        let cnt = builder.build_load(i64t, db, "dcdc").unwrap().into_int_value();
        let capp = unsafe { builder.build_gep(i64t, db, &[i64t.const_int(1, false)], "dccp") }.unwrap();
        let cap = builder.build_load(i64t, capp, "dcca").unwrap().into_int_value();
        let bytes = builder.build_int_add(i64t.const_int(16, false), builder.build_int_mul(cap, i64t.const_int(40, false), "dcby").unwrap(), "dcby2").unwrap();
        let nd = builder.build_call(malloc, &[bytes.into()], "dcnm").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let ndb = builder.build_pointer_cast(nd, i64t.ptr_type(inkwell::AddressSpace::from(0)), "dcnd").unwrap();
        let _ = builder.build_store(ndb, i64t.const_int(0, false));
        let _ = builder.build_store(unsafe { builder.build_gep(i64t, ndb, &[i64t.const_int(1, false)], "dcnc") }.unwrap(), cap);
        let slots = unsafe { builder.build_gep(ctx.i8_type(), nd, &[i64t.const_int(16, false)], "dcsp") }.unwrap();
        let sslots = unsafe { builder.build_gep(ctx.i8_type(), d, &[i64t.const_int(16, false)], "dcssp") }.unwrap();
        let iv = builder.build_alloca(i64t, "dci4").unwrap();
        let _ = builder.build_store(iv, i64t.const_int(0, false));
        let head = ctx.append_basic_block(dcopy_dict, "dch");
        let body = ctx.append_basic_block(dcopy_dict, "dcb");
        let inc = ctx.append_basic_block(dcopy_dict, "dci5");
        let done = ctx.append_basic_block(dcopy_dict, "dcd2");
        let _ = builder.build_unconditional_branch(head);
        builder.position_at_end(head);
        let cur = builder.build_load(i64t, iv, "dccur").unwrap().into_int_value();
        let cond = builder.build_int_compare(IntPredicate::SLT, cur, cnt, "dcc2").unwrap();
        let _ = builder.build_conditional_branch(cond, body, done);
        builder.position_at_end(body);
        {
            let off = builder.build_int_mul(cur, i64t.const_int(40, false), "dco").unwrap();
            let entryp = unsafe { builder.build_gep(ctx.i8_type(), sslots, &[off], "dcep") }.unwrap();
            let nentry = unsafe { builder.build_gep(ctx.i8_type(), slots, &[off], "dcne") }.unwrap();
            let keyp = builder.build_load(i8pt, entryp, "dck").unwrap().into_pointer_value();
            let kpp = builder.build_pointer_cast(nentry, i8pt.ptr_type(inkwell::AddressSpace::from(0)), "dckp").unwrap();
            let _ = builder.build_store(kpp, keyp);
            let xv = builder.build_pointer_cast(unsafe { builder.build_gep(ctx.i8_type(), entryp, &[i64t.const_int(8, false)], "dcxv") }.unwrap(), xval_pt, "dcxv2").unwrap();
            let nv = builder.build_call(dcopy, &[xv.into()], "dcnv").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
            let nvp = unsafe { builder.build_gep(ctx.i8_type(), nentry, &[i64t.const_int(8, false)], "dcnv2") }.unwrap();
            let _ = builder.build_call(memcpy, &[nvp.into(), builder.build_pointer_cast(nv, i8pt, "dcnv3").unwrap().into(), i64t.const_int(32, false).into()], "dcm2");
            let ni = builder.build_int_add(cur, i64t.const_int(1, false), "dcn2").unwrap();
            let _ = builder.build_store(iv, ni);
            let _ = builder.build_store(ndb, ni); // 同步副本 count（否则副本恒为空字典）
            let _ = builder.build_unconditional_branch(inc);
        }
        builder.position_at_end(inc);
        let _ = builder.build_unconditional_branch(head);
        builder.position_at_end(done);
        let _ = builder.build_return(Some(&nd));
    }
    {
        // __dcopy_arr(a: XVal*, len) -> i8*：逐元素递归复制
        let entry = ctx.append_basic_block(dcopy_arr, "entry");
        builder.position_at_end(entry);
        let a = dcopy_arr.get_nth_param(0).unwrap().into_pointer_value();
        let len = dcopy_arr.get_nth_param(1).unwrap().into_int_value();
        let bytes = builder.build_int_mul(len, i64t.const_int(32, false), "dcab").unwrap();
        let na = builder.build_call(malloc, &[bytes.into()], "dcam").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let nax = builder.build_pointer_cast(na, xval_pt, "dcax").unwrap();
        let iv = builder.build_alloca(i64t, "dci6").unwrap();
        let _ = builder.build_store(iv, i64t.const_int(0, false));
        let head = ctx.append_basic_block(dcopy_arr, "dcah");
        let body = ctx.append_basic_block(dcopy_arr, "dcab2");
        let inc = ctx.append_basic_block(dcopy_arr, "dcai");
        let done = ctx.append_basic_block(dcopy_arr, "dcad");
        let _ = builder.build_unconditional_branch(head);
        builder.position_at_end(head);
        let cur = builder.build_load(i64t, iv, "dccur2").unwrap().into_int_value();
        let cond = builder.build_int_compare(IntPredicate::SLT, cur, len, "dcc3").unwrap();
        let _ = builder.build_conditional_branch(cond, body, done);
        builder.position_at_end(body);
        {
            let el = unsafe { builder.build_gep(xval_ty, a, &[cur], "dcae") }.unwrap();
            let nv = builder.build_call(dcopy, &[el.into()], "dcan").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
            let ne = unsafe { builder.build_gep(xval_ty, nax, &[cur], "dcane") }.unwrap();
            let _ = builder.build_call(memcpy, &[builder.build_pointer_cast(ne, i8pt, "dcan2").unwrap().into(), builder.build_pointer_cast(nv, i8pt, "dcan3").unwrap().into(), i64t.const_int(32, false).into()], "dcm3");
            let ni = builder.build_int_add(cur, i64t.const_int(1, false), "dcn3").unwrap();
            let _ = builder.build_store(iv, ni);
            let _ = builder.build_unconditional_branch(inc);
        }
        builder.position_at_end(inc);
        let _ = builder.build_unconditional_branch(head);
        builder.position_at_end(done);
        let _ = builder.build_return(Some(&na));
    }

    // ===== 异常运行时（try/throw/catch，对标解释器 ThrowMarker 跨栈冒泡）=====
    // mingw x64 下 C 的 setjmp 是宏（展开为 _setjmp(buf, frame_address)），IR 里直接调 _setjmp。
    // _setjmp 必须标 returns_twice，否则 mem2reg/gvn 会把它当普通调用误优化。
    let sj_ptr = ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
    let setjmp_ty = ctx.i32_type().fn_type(&[sj_ptr.into(), sj_ptr.into()], false);
    let setjmp = module.add_function("_setjmp", setjmp_ty, None);
    for kind in ["returns_twice", "nounwind"] {
        // 注意：长度不含结尾 NUL，否则查不到 kind id（返回 0 → 非法属性组）
        let kid = unsafe {
            llvm_sys::core::LLVMGetEnumAttributeKindForName(kind.as_ptr().cast(), kind.len())
        };
        setjmp.add_attribute(
            inkwell::attributes::AttributeLoc::Function,
            ctx.create_enum_attribute(kid, 0),
        );
    }
    let longjmp_ty = ctx.void_type().fn_type(&[sj_ptr.into(), ctx.i32_type().into()], false);
    let longjmp = module.add_function("longjmp", longjmp_ty, None);
    {
        let kid = unsafe {
            llvm_sys::core::LLVMGetEnumAttributeKindForName(b"noreturn".as_ptr().cast(), 8)
        };
        longjmp.add_attribute(
            inkwell::attributes::AttributeLoc::Function,
            ctx.create_enum_attribute(kid, 0),
        );

    }
    let dtoa_ty = i8pt.fn_type(&[ctx.f64_type().into()], false);
    let xdtoa = module.add_function("x_dtoa", dtoa_ty, None);
    {
        let e = ctx.append_basic_block(xdtoa, "entry");
        builder.position_at_end(e);
        let f = xdtoa.get_nth_param(0).unwrap().into_float_value();
        let tmp = builder.build_call(malloc, &[i64t.const_int(400, false).into()], "dtt").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let dslot = builder.build_alloca(ctx.i32_type(), "dall").unwrap();
        let _ = builder.build_store(dslot, ctx.i32_type().const_int(0, false));
        let loopbb = ctx.append_basic_block(xdtoa, "dloop");
        let bodybb = ctx.append_basic_block(xdtoa, "dbody");
        let nextbb = ctx.append_basic_block(xdtoa, "dnext");
        let foundbb = ctx.append_basic_block(xdtoa, "dfound");
        let fallbb = ctx.append_basic_block(xdtoa, "dfall");
        let _ = builder.build_unconditional_branch(loopbb);
        builder.position_at_end(loopbb);
        let d = builder.build_load(ctx.i32_type(), dslot, "dl").unwrap().into_int_value();
        let done = builder.build_int_compare(IntPredicate::SGT, d, ctx.i32_type().const_int(17, false), "d17").unwrap();
        let _ = builder.build_conditional_branch(done, fallbb, bodybb);
        builder.position_at_end(bodybb);
        // 定位十进制（对标解释器 Rust f64 Display：180.0 → "180"，绝无科学计数法）：
        // 从 0 位小数起逐步加精度，%.*f 首次往返匹配即返回；极大/极小值落到 %.17g 兜底
        let fg = builder.build_global_string_ptr("%.*f", "dfg").unwrap();
        let _ = builder.build_call(snprintf, &[tmp.into(), i64t.const_int(64, false).into(), fg.as_pointer_value().into(), d.into(), f.into()], "dsn");
        let nptr = i8pt.const_null();
        let g = builder.build_call(strtod, &[tmp.into(), nptr.into()], "dst").unwrap().try_as_basic_value().unwrap_basic().into_float_value();
        let eq = builder.build_float_compare(FloatPredicate::OEQ, g, f, "deq").unwrap();
        let _ = builder.build_conditional_branch(eq, foundbb, nextbb);
        builder.position_at_end(foundbb);
        let _ = builder.build_return(Some(&tmp));
        builder.position_at_end(nextbb);
        let d2 = builder.build_int_add(d, ctx.i32_type().const_int(1, false), "dn").unwrap();
        let _ = builder.build_store(dslot, d2);
        let _ = builder.build_unconditional_branch(loopbb);
        builder.position_at_end(fallbb);
        let fg2 = builder.build_global_string_ptr("%.17g", "dfg2").unwrap();
        let _ = builder.build_call(snprintf, &[tmp.into(), i64t.const_int(64, false).into(), fg2.as_pointer_value().into(), f.into()], "df2");
        let _ = builder.build_return(Some(&tmp));
    }
    let frameaddr_ty = sj_ptr.fn_type(&[ctx.i32_type().into()], false);
    let frameaddr = module.add_function("llvm.frameaddress.p0", frameaddr_ty, None);

    // ===== TideFlow static 模式运行时：水位栈段 bump 分配器（生成 exe 自包含）=====
    // 静态 16MB 段 + bump 指针；rise 记水位，fall 一条 store 回退；分配 = 指针加法
    const WL_CAP: u64 = 16 * 1024 * 1024;
    let wlbuf_ty = ctx.i8_type().array_type(WL_CAP as u32);
    let wl_buf = module.add_global(wlbuf_ty, Some(inkwell::AddressSpace::from(0)), "__wl_buf");
    wl_buf.set_initializer(&wlbuf_ty.const_zero());
    let wl_top = module.add_global(ctx.i64_type(), Some(inkwell::AddressSpace::from(0)), "__wl_top");
    wl_top.set_initializer(&ctx.i64_type().const_int(0, false));
    // 水位栈：全局 marks 数组 + 深度计数（帧基址保存/恢复，循环内无 alloca 堆积）
    let wl_marks = module.add_global(ctx.i64_type().array_type(1024), Some(inkwell::AddressSpace::from(0)), "__wl_marks");
    wl_marks.set_initializer(&ctx.i64_type().array_type(1024).const_zero());
    let wl_mdepth = module.add_global(ctx.i64_type(), Some(inkwell::AddressSpace::from(0)), "__wl_mdepth");
    wl_mdepth.set_initializer(&ctx.i64_type().const_int(0, false));
    // __wl_rise()：记录当前水位到全局水位栈（marks[depth]），depth+1
    let wl_rise = module.add_function("__wl_rise", ctx.void_type().fn_type(&[], false), None);
    {
        let e = ctx.append_basic_block(wl_rise, "entry");
        builder.position_at_end(e);
        let t = builder.build_load(ctx.i64_type(), wl_top.as_pointer_value(), "wrt").unwrap().into_int_value();
        let d = builder.build_load(ctx.i64_type(), wl_mdepth.as_pointer_value(), "wrd").unwrap().into_int_value();
        let slot = unsafe { builder.build_in_bounds_gep(ctx.i64_type(), wl_marks.as_pointer_value(), &[d], "wrslot") }.unwrap();
        let _ = builder.build_store(slot, t);
        let d1 = builder.build_int_add(d, i64t.const_int(1, false), "wrd1").unwrap();
        let _ = builder.build_store(wl_mdepth.as_pointer_value(), d1);
        let _ = builder.build_return(None);
    }
    // __wl_fall()：depth-1，从水位栈取回基址，top 回退（一条 store）
    let wl_fall = module.add_function("__wl_fall", ctx.void_type().fn_type(&[], false), None);
    {
        let e = ctx.append_basic_block(wl_fall, "entry");
        builder.position_at_end(e);
        let d = builder.build_load(ctx.i64_type(), wl_mdepth.as_pointer_value(), "wfd").unwrap().into_int_value();
        let has = builder.build_int_compare(IntPredicate::UGT, d, i64t.const_int(0, false), "wfh").unwrap();
        let okbb = ctx.append_basic_block(wl_fall, "wfok");
        let outbb = ctx.append_basic_block(wl_fall, "wfout");
        let _ = builder.build_conditional_branch(has, okbb, outbb);
        builder.position_at_end(okbb);
        let d1 = builder.build_int_sub(d, i64t.const_int(1, false), "wfd1").unwrap();
        let m = unsafe { builder.build_in_bounds_gep(ctx.i64_type(), wl_marks.as_pointer_value(), &[d1], "wfm") }.unwrap();
        let mv = builder.build_load(ctx.i64_type(), m, "wfmv").unwrap().into_int_value();
        let _ = builder.build_store(wl_top.as_pointer_value(), mv);
        let _ = builder.build_store(wl_mdepth.as_pointer_value(), d1);
        let _ = builder.build_unconditional_branch(outbb);
        builder.position_at_end(outbb);
        let _ = builder.build_return(None);
    }
    // __wl_alloc(size) -> i8*：16 对齐 bump，段满退 malloc（大对象/溢出路径）
    let wl_alloc = module.add_function("__wl_alloc", i8pt.fn_type(&[i64t.into()], false), None);
    {
        let e = ctx.append_basic_block(wl_alloc, "entry");
        builder.position_at_end(e);
        let sz0 = wl_alloc.get_nth_param(0).unwrap().into_int_value();
        // size 向上对齐到 16
        let a16 = i64t.const_int(16, false);
        let szp = builder.build_int_add(sz0, a16, "wszp").unwrap();
        let szr = builder.build_int_unsigned_rem(szp, a16, "wszr").unwrap();
        let sz = builder.build_int_sub(szp, szr, "wsza").unwrap();
        let old = builder.build_load(ctx.i64_type(), wl_top.as_pointer_value(), "wold").unwrap().into_int_value();
        let new = builder.build_int_add(old, sz, "wnew").unwrap();
        let over = builder.build_int_compare(IntPredicate::UGT, new, i64t.const_int(WL_CAP, false), "wover").unwrap();
        // 快路径：__wl_buf + old（i8 单下标 gep = 字节步长）
        let buf8 = builder.build_pointer_cast(wl_buf.as_pointer_value(), i8pt, "wb8").unwrap();
        let fastp = unsafe { builder.build_in_bounds_gep(ctx.i8_type(), buf8, &[old], "wfast") }.unwrap();
        // 慢路径：malloc
        let slowp = builder.build_call(malloc, &[sz.into()], "wslow").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let res = builder.build_select(over, slowp, fastp, "wres").unwrap().into_pointer_value();
        let _ = builder.build_store(wl_top.as_pointer_value(), new);
        let _ = builder.build_return(Some(&res));
    }

    // 全局异常栈：深度计数 + jmp_buf 数组（每个 64×i64 = 512B，win64 jmp_buf 200B 左右，余量充足）
    // + 每层 try 的异常值槽位（xval）
    let xj_depth = module.add_global(ctx.i64_type(), Some(inkwell::AddressSpace::from(0)), "xj_depth");
    xj_depth.set_initializer(&ctx.i64_type().const_int(0, false));
    let jbuf_ty = ctx.i64_type().array_type(64);
    let bufs_ty = jbuf_ty.array_type(64);
    let xj_bufs = module.add_global(bufs_ty, Some(inkwell::AddressSpace::from(0)), "xj_bufs");
    xj_bufs.set_initializer(&bufs_ty.const_zero());
    let vals_ty = xval_ty.array_type(64);
    let xj_vals = module.add_global(vals_ty, Some(inkwell::AddressSpace::from(0)), "xj_vals");
    xj_vals.set_initializer(&vals_ty.const_zero());

    let mut g = Gen {
        ctx: &ctx,
        builder,
        xval_ty,
        printf,
        module,
        vars: HashMap::new(),
        fns: HashMap::new(),
        loop_stack: Vec::new(),
        mods: HashMap::new(),
        mod_consts: HashMap::new(),
        mod_names: HashMap::new(),
        cur_mod: None,
        classes: HashMap::new(),
        var_class: HashMap::new(),
        cur_class: None,
        mod_classes: HashMap::new(),
        malloc,
        strlen,
        memcpy,
        strcmp,
        strstr,
        memcmp,
        exit,
        snprintf,
        dcopy,
        fabs,
        getchar,
        strtoll,
        strtod,
        gsf,
        xdtoa,
        wl_alloc,
        wl_rise,
        wl_fall,
        lambda_fn: HashMap::new(),
        fn_thunks: HashMap::new(),
        mod_lets: HashMap::new(),
        mod_globals: HashMap::new(),
        last_lambda: None,
        lambda_count: 0,
        entry: None,
        body_blk: None,
        setjmp,
        longjmp,
        frameaddr,
        xj_depth,
        xj_bufs,
        xj_vals,
        gens: HashMap::new(),
        gen_bodies: HashMap::new(),
        seg_fns: Vec::new(),
        gen_next: None,
        seg_total: 0,
    };

    // 收集 import：加载 std 模块 .x 并注册模块函数/常量
    g.collect_imports(&ast);
    g.collect_module_refs(&ast);
    g.filter_module_deps();

    // ===== 注册生成器函数（分段状态机）=====
    // 对标解释器：仅平铺 yield（body_has_yield 且无嵌套 yield）；含 return 的函数体
    // 会破坏分段函数的 void 返回，一并排除（回落为普通函数调用）。
    {
        let mut register = |g: &mut Gen, name: String, params: &[String], body: &[crate::Stmt]| {
            if !crate::body_has_yield(body) || crate::body_has_nested_yield(body) { return; }
            if body_has_return(body) { return; }
            // 帧槽位：参数在前，其后为函数体内所有 let/const 变量（跨 yield 持久化）
            let mut slots: Vec<String> = params.to_vec();
            let mut seen: std::collections::HashSet<String> = params.iter().cloned().collect();
            collect_gen_slots(body, &mut slots, &mut seen);
            let seg_count = 1 + body.iter().filter(|s| matches!(s, crate::Stmt::Yield(..))).count();
            g.gen_bodies.insert(name.clone(), (params.to_vec(), body.to_vec()));
            g.gens.insert(name, GenReg { seg_base: g.seg_total, seg_count, params: params.to_vec(), slots });
            g.seg_total += seg_count;
        };
        for st in &ast {
            if let crate::Stmt::FnDef(name, params, _modes, body, _ret, _line) = st {
                register(&mut g, name.clone(), params, body);
            }
        }
        let mods_snapshot: Vec<(String, Vec<(String, Vec<String>, Vec<crate::Stmt>)>)> =
            g.mods.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for (modname, fns) in mods_snapshot {
            for (fnname, params, body) in fns {
                let sym = format!("{}__{}", modname.replace("::", "__"), fnname);
                register(&mut g, sym, &params, &body);
            }
        }
    }

    // 生成器分发器 __gen_next 必须先于任何模块函数体生成（函数体可能调用生成器 next）
    {
        let gn_ty = g.ctx.i64_type().fn_type(&[g.xval_ptr().into()], false);
        let gn = g.module.add_function("__gen_next", gn_ty, None);
        g.gen_next = Some(gn);
    }

    // 模块级 let 变量 -> LLVM 全局（在 main 顶层初始化；模块函数读写该全局）
    for (name, _e) in &g.mod_lets {
        let gv = g.module.add_global(g.xval_ty, None, &format!("mg_{}", name.replace("::", "__")));
        gv.set_initializer(&g.xval_ty.const_zero());
        g.mod_globals.insert(name.clone(), gv);
    }

    // 全局提升：主文件顶层 let/const 若被任意顶层函数/类方法引用（读或写），
    // 提升为 LLVM 全局使函数内可访问（对标解释器的全局作用域）。此前仅出现在
    // 赋值目标位置的变量（如函数内 running = false）不会被识别，生成时报「变量未定义」。
    {
        let mut top_lets: HashSet<String> = HashSet::new();
        for st in &ast {
            if let Stmt::Let(id, _, _) | Stmt::Const(id, _, _) = st {
                top_lets.insert(interner().lookup(*id));
            }
        }
        let mut refs: HashSet<String> = HashSet::new();
        for st in &ast {
            Gen::scan_stmt_ids(st, &mut refs);
        }
        for n in refs {
            if top_lets.contains(&n) {
                let gv = g.module.add_global(g.xval_ty, None, &format!("mg_{}", n.replace("::", "__")));
                gv.set_initializer(&g.xval_ty.const_zero());
                g.mod_globals.insert(n, gv);
            }
        }
    }

    // pass1：预声明所有顶层用户函数
    for st in &ast {
        if let Stmt::FnDef(name, params, _modes, _body, _ret, _line) = st {
            let argtys = params.iter().map(|_| g.xval_ptr().into()).collect::<Vec<inkwell::types::BasicMetadataTypeEnum>>();
            let ft = g.xval_ptr().fn_type(&argtys, false);
            // 用户 fn main 不得占用 C 入口符号 main（返回 ptr 会让进程退出码=指针低位，
            // 如 test_arr2 的 1530918992）；真实入口是下方 i32 wrapper，用户 main 改名 xl_main
            let sym = if name == "main" { "xl_main" } else { name.as_str() };
            let fv = g.module.add_function(sym, ft, None);
            g.fns.insert(name.clone(), fv);
        }
    }
    // 预声明模块函数（符号名 = 模块路径 sanitize + fn 名）
    // 同一符号只声明一次：std 根目录多文件同名函数 sanitize 后撞符号，
    // 重复 add_function 会让 g.fns 键被不同参数量的函数覆盖 → gen 期参数错位
    let mut declared: HashSet<String> = HashSet::new();
    for (modname, fns) in &g.mods {
        for (fnname, params, _body) in fns {
            let sym = format!("{}__{}", modname.replace("::", "__"), fnname);
            if !declared.insert(sym.clone()) { continue; }
            let argtys = params.iter().map(|_| g.xval_ptr().into()).collect::<Vec<inkwell::types::BasicMetadataTypeEnum>>();
            let ft = g.xval_ptr().fn_type(&argtys, false);
            let fv = g.module.add_function(&sym, ft, None);
            g.fns.insert(sym, fv);
        }
    }

    let main_ty = ctx.i32_type().fn_type(&[], false);
    let main_fn = g.module.add_function("main", main_ty, None);
    let entry = ctx.append_basic_block(main_fn, "entry");
    let alloc_blk = ctx.append_basic_block(main_fn, "alloc");
    let body = ctx.append_basic_block(main_fn, "body");
    g.builder.position_at_end(entry);
    let cp65001 = ctx.i32_type().const_int(65001, false);
    let _ = g.builder.build_call(g.ext("SetConsoleOutputCP"), &[cp65001.into()], "ccp1");
    let _ = g.builder.build_call(g.ext("SetConsoleCP"), &[cp65001.into()], "ccp2");
    let _ = g.builder.build_unconditional_branch(alloc_blk);
    // alloc 块保持开放（无 terminator），所有 alloca 追加于此
    g.builder.position_at_end(alloc_blk);
    g.entry = Some(alloc_blk);
    g.body_blk = Some(body);
    g.builder.position_at_end(body);

    // ===== 惰性导入：可达性闭包，只生成被引用的模块函数（减 exe 体积/编译时间）=====
    // 解释器按需动态解析任意模块函数；AOT 只生成静态可达的子集：
    // 主文件（含其类/lambda）直接引用的名字为种子，函数体内调用/取值的名字逐层扩展。
    let mut lazy_idx: HashMap<String, (String, Vec<String>, Vec<Stmt>)> = HashMap::new(); // sym -> (模块, params, body)
    for (m, fns) in &g.mods {
        for (n, p, b) in fns {
            let sym = format!("{}__{}", m.replace("::", "__"), n);
            lazy_idx.entry(sym.clone()).or_insert_with(|| (m.clone(), p.clone(), b.clone()));
        }
    }
    let mut selected: HashSet<String> = HashSet::new();
    let mut selected_classes: HashSet<String> = HashSet::new(); // 选中的模块类（模块::类名）
    let mut lazy_queue: Vec<(String, String, Vec<String>, Vec<Stmt>)> = Vec::new(); // (cm, sym, params, body)
    {
        let mut names0: Vec<String> = Vec::new();
        for st in &ast { lazy_scan_stmt(st, &mut names0); }
        for n in names0 {
            lazy_add(&g, &n, "", &lazy_idx, &mut selected, &mut lazy_queue);
            lazy_add_class(&g, &n, &mut selected_classes, &mut lazy_queue);
        }
    }
    while let Some((cm, sym, _p, b)) = lazy_queue.pop() {
        let mut names: Vec<String> = Vec::new();
        for st in &b { lazy_scan_stmt(st, &mut names); }
        for n in names {
            lazy_add(&g, &n, &cm, &lazy_idx, &mut selected, &mut lazy_queue);
            lazy_add_class(&g, &n, &mut selected_classes, &mut lazy_queue);
        }
    }

    // 编译模块函数体（独立于 main，编译后回 main 插入块）
    let mods_snapshot: Vec<(String, Vec<(String, Vec<String>, Vec<Stmt>)>)> =
        g.mods.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let mut generated_syms: HashSet<String> = HashSet::new();
    for (modname, fns) in mods_snapshot {
        let main_pos = g.builder.get_insert_block().unwrap();
        let saved_mod = g.cur_mod.clone();
        g.cur_mod = Some(modname.clone());
        for (fnname, params, body) in fns {
            let sym = format!("{}__{}", modname.replace("::", "__"), fnname);
            // 同一符号只生成一次：std 根目录多文件同名函数 sanitize 后会撞符号，
            // 重复 add_function 会让 g.fns 键被不同参数量的函数覆盖 → 参数错位
            if !generated_syms.insert(sym.clone()) {
                eprintln!("[cg] skip dup sym: {}", sym);
                continue;
            }
            // 惰性导入：未被可达性闭包选中的函数不生成（预声明已存在但无调用点 → 死代码）
            if !selected.contains(&sym) {
                continue;
            }
            eprintln!("[cg] gen fn: {}::{}", modname, fnname);
            if let Err(ge) = g.gen_function(&sym, &params, &body) { eprintln!("[cg] gen_function {} ERR: {}", sym, ge); }
            g.builder.position_at_end(main_pos);
        }
        g.cur_mod = saved_mod;
    }
    // ==== class 支持：注册类 + 生成方法/构造器独立函数 ====
    for st in &ast {
        if let Stmt::Class(def, _l) = st {
            let cname = def.name.clone();
            let mut methods = HashMap::new();
            for (mname_id, func) in &def.methods {
                methods.insert(interner().lookup(*mname_id), func.clone());
            }
            let ctor = def.constructor.clone();
            // 字段布局对齐解释器：沿继承链父类在前（build_field_index），fields 在前、private_fields 在后
            let mut all_fields: Vec<String> = Vec::new();
            {
                let mut chain: Vec<&crate::ClassDef> = vec![def];
                let mut sc = def.superclass.clone();
                while let Some(pn) = sc {
                    match ast.iter().find_map(|s| if let Stmt::Class(d, _) = s { if d.name == pn { Some(d) } else { None } } else { None }) {
                        Some(pd) => { chain.push(pd); sc = pd.superclass.clone(); }
                        None => break,
                    }
                }
                for cd in chain.iter().rev() {
                    for f in cd.fields.iter().map(|f| interner().lookup(*f)) {
                        if !all_fields.contains(&f) { all_fields.push(f); }
                    }
                    for f in cd.private_fields.iter().map(|f| interner().lookup(*f)) {
                        if !all_fields.contains(&f) { all_fields.push(f); }
                    }
                }
            }
            g.classes.insert(cname.clone(), ClassInfo { fields: all_fields, methods, ctor, superclass: def.superclass.clone() });
        }
    }
    for st in &ast {
        if let Stmt::Class(def, _l) = st {
            let cname = def.name.clone();
            let main_pos = g.builder.get_insert_block().unwrap();
            g.cur_class = Some(cname.clone());
            // 方法签名统一前置 self（调用点总是先传实例；解释器对无 self 声明的方法同样隐式绑定）
            let self_params = |ps: &[String]| -> Vec<String> {
                if ps.first().map(|s| s == "self").unwrap_or(false) { ps.to_vec() }
                else { std::iter::once("self".to_string()).chain(ps.iter().cloned()).collect() }
            };
            if let Some(f) = &def.constructor {
                let sym = format!("cls__{}__{}", cname.replace("::", "__"), f.name);
                let allp = self_params(&f.params);
                let argtys = allp.iter().map(|_| g.xval_ptr().into()).collect::<Vec<inkwell::types::BasicMetadataTypeEnum>>();
                let ft = g.xval_ptr().fn_type(&argtys, false);
                let fv = g.module.add_function(&sym, ft, None);
                g.fns.insert(sym.clone(), fv);
                if let Err(ge) = g.gen_function(&sym, &allp, &f.body) { eprintln!("[cg] gen_function {} ERR: {}", sym, ge); }
                g.builder.position_at_end(main_pos);
            }
            for (mname_id, func) in &def.methods {
                let sym = format!("cls__{}__{}", cname.replace("::", "__"), interner().lookup(*mname_id));
                let allp = self_params(&func.params);
                let argtys = allp.iter().map(|_| g.xval_ptr().into()).collect::<Vec<inkwell::types::BasicMetadataTypeEnum>>();
                let ft = g.xval_ptr().fn_type(&argtys, false);
                let fv = g.module.add_function(&sym, ft, None);
                g.fns.insert(sym.clone(), fv);
                if let Err(ge) = g.gen_function(&sym, &allp, &func.body) { eprintln!("[cg] gen_function {} ERR: {}", sym, ge); }
                g.builder.position_at_end(main_pos);
            }
            g.cur_class = None;
        }
    }
    // 模块 class：注册双键(短名/全路径) + 生成构造器/方法函数（符号用全路径 ckey sanitize）
    let mcs: Vec<(String, Vec<crate::ClassDef>)> = g.mod_classes.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (modpath, clist) in mcs {
        let saved_mod = g.cur_mod.clone();
        g.cur_mod = Some(modpath.clone());
        for def in &clist {
            let ckey = format!("{}::{}", modpath, def.name);
            if !g.classes.contains_key(&ckey) {
                let mut methods = HashMap::new();
                for (mname_id, func) in &def.methods {
                    methods.insert(interner().lookup(*mname_id), func.clone());
                }
                let info = ClassInfo { fields: {
                    let mut af: Vec<String> = def.fields.iter().map(|f| interner().lookup(*f)).collect();
                    af.extend(def.private_fields.iter().map(|f| interner().lookup(*f)));
                    af
                }, methods, ctor: def.constructor.clone(), superclass: def.superclass.clone() };
                g.classes.insert(def.name.clone(), info.clone());
                g.classes.insert(ckey.clone(), info);
            }
            let main_pos = g.builder.get_insert_block().unwrap();
            g.cur_class = Some(ckey.clone());
            let mlist: Vec<(String, Vec<String>, Vec<Stmt>)> = {
                let mut v: Vec<(String, Vec<String>, Vec<Stmt>)> = Vec::new();
                if let Some(f) = &def.constructor { v.push((f.name.clone(), f.params.clone(), f.body.clone())); }
                for (mname_id, func) in &def.methods { v.push((interner().lookup(*mname_id), func.params.clone(), func.body.clone())); }
                // 静态方法：作为普通函数生成（无 self，对标解释器 call_func(func, args)）
                for (mname_id, func) in &def.statics { v.push((interner().lookup(*mname_id), func.params.clone(), func.body.clone())); }
                v
            };
            // 静态方法名集合：生成后按「模块::类::方法」注册 mod_names（对标解释器 模块.类.方法() 调用路径）
            let static_names: HashSet<String> = def.statics.keys().map(|k| interner().lookup(*k)).collect();
            let compiled_set: HashSet<String> = {
                let mut s = HashSet::new();
                for (m, fns) in &g.mods { for (n, _, _) in fns { s.insert(format!("{}__{}", m.replace("::", "__"), n)); } }
                s
            };
            for (mname, params, body) in &mlist {
                // 惰性导入门控：构造器/方法仅在类被实例化可达时生成；
                // 静态方法作为普通函数，按函数闭包 selected 门控
                if static_names.contains(mname) {
                    if !selected.contains(&format!("cls__{}__{}", ckey.replace("::", "__"), mname)) { continue; }
                } else if !selected_classes.contains(&ckey) {
                    continue;
                }
                let mut pvars: HashSet<String> = params.iter().cloned().collect();
                if !g.precheck_stmts(body, &mut pvars, &modpath, mname, &compiled_set) { continue; }
                let syms = vec![
                    format!("cls__{}__{}", def.name.replace("::", "__"), mname),
                    format!("cls__{}__{}", ckey.replace("::", "__"), mname),
                ];
                for sym in &syms {
                    let argtys = params.iter().map(|_| g.xval_ptr().into()).collect::<Vec<inkwell::types::BasicMetadataTypeEnum>>();
                    let ft = g.xval_ptr().fn_type(&argtys, false);
                    let fv = g.module.add_function(sym, ft, None);
                    g.fns.insert(sym.clone(), fv);
                    if let Err(ge) = g.gen_function(sym, params, body) { eprintln!("[cg] gen_function {} ERR: {}", sym, ge); }
                    g.builder.position_at_end(main_pos);
                }
                // 静态方法：按「模块::类::方法」注册，使 std.math.figure.Perimeter.circle() 这类
                // 点路径调用（parser 折叠为 :: 全名）能经 mod_names 解析到生成的符号
                if static_names.contains(mname) {
                    g.mod_names.insert(format!("{}::{}", ckey, mname), format!("cls__{}__{}", ckey.replace("::", "__"), mname));
                }
            }
            g.cur_class = None;
        }
        g.cur_mod = saved_mod;
    }
    eprintln!("[cg] all module fns done");

    // ===== 生成器：分段函数 + __gen_next 分发器 =====
    // 帧 = xval 数组：[0]=段号 [1]=状态(0=已产出/1=结束) [2]=产出值 [3..]=变量槽
    {
        let gn = g.gen_next.unwrap();
        let void_ty = g.ctx.void_type();
        let void_ptr_ty = void_ty.fn_type(&[g.xval_ptr().into()], false);
        // 逐生成器切分函数体：段 = [语句...] + yield 表达式（段末求值产出）
        let gens_snapshot: Vec<(String, GenReg)> = g.gens.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for (name, reg) in gens_snapshot {
            let (params, body) = g.gen_bodies.get(&name).cloned().expect("生成器函数体缺失");
            let _ = params;
            // 切分：顶层 Yield 为段界
            let mut segs: Vec<(&[crate::Stmt], Option<&crate::Expr>)> = Vec::new();
            let mut start = 0usize;
            for (i, s) in body.iter().enumerate() {
                if let crate::Stmt::Yield(ye, _) = s {
                    segs.push((&body[start..i], Some(ye)));
                    start = i + 1;
                }
            }
            segs.push((&body[start..], None));
            for (si, (stmts, yexpr)) in segs.iter().enumerate() {
                let gid = reg.seg_base + si;
                let fv = g.module.add_function(&format!("__gen_seg{}", gid), void_ptr_ty, None);
                g.seg_fns.push(fv);
                let entry = g.ctx.append_basic_block(fv, "entry");
                let alloc_blk = g.ctx.append_basic_block(fv, "alloc");
                let sbody = g.ctx.append_basic_block(fv, "body");
                g.builder.position_at_end(entry);
                let _ = g.builder.build_unconditional_branch(alloc_blk);
                g.builder.position_at_end(alloc_blk);
                let saved_entry = g.entry;
                let saved_body = g.body_blk;
                g.entry = Some(alloc_blk);
                g.body_blk = Some(sbody);
                g.builder.position_at_end(sbody);
                let frame = fv.get_nth_param(0).unwrap().into_pointer_value();
                // 变量槽：名字 → 帧 [3+i]
                let saved_vars = std::mem::take(&mut g.vars);
                for (i, sname) in reg.slots.iter().enumerate() {
                    g.vars.insert(sname.clone(), g.frame_elem(frame, 3 + i as u64));
                }
                let mut had_err: Option<String> = None;
                for s in *stmts {
                    if let Err(e) = g.gen_stmt(s) { had_err = Some(e); break; }
                }
                if had_err.is_none() {
                    if let Some(ye) = yexpr {
                        // 段末 yield：产出值写帧，状态=0，段号推进到下一段
                        match g.gen_expr(ye) {
                            Ok(v) => {
                                g.copy(g.frame_elem(frame, 2), v);
                                g.frame_set_i64(frame, 1, g.ctx.i64_type().const_int(0, false));
                                g.frame_set_i64(frame, 0, g.ctx.i64_type().const_int((gid + 1) as u64, false));
                            }
                            Err(e) => had_err = Some(e),
                        }
                    } else {
                        // 最后一段走完：状态=1（结束）
                        g.frame_set_i64(frame, 1, g.ctx.i64_type().const_int(1, false));
                    }
                }
                // alloc 块收尾 + 兜底 ret void
                g.builder.position_at_end(alloc_blk);
                if g.builder.get_insert_block().unwrap().get_terminator().is_none() {
                    let _ = g.builder.build_unconditional_branch(sbody);
                }
                for bb in fv.get_basic_blocks() {
                    g.builder.position_at_end(bb);
                    if bb.get_terminator().is_none() {
                        let _ = g.builder.build_return(None);
                    }
                }
                g.entry = saved_entry;
                g.body_blk = saved_body;
                g.vars = saved_vars;
                if let Some(e) = had_err {
                    return Err(format!("生成器 {} 第 {} 段生成失败: {}", name, si, e));
                }
            }
        }
        // 分发器函数体：按帧内段号 switch 到对应分段函数，返回状态
        let entry = g.ctx.append_basic_block(gn, "entry");
        let retbb = g.ctx.append_basic_block(gn, "gnret");
        let defbb = g.ctx.append_basic_block(gn, "gndef");
        let mut cases: Vec<_> = Vec::new();
        let mut seg_bbs: Vec<_> = Vec::new();
        g.builder.position_at_end(entry);
        let gframe = gn.get_nth_param(0).unwrap().into_pointer_value();
        let gidx = g.frame_get_i64(gframe, 0);
        let nsegs = g.seg_fns.len();
        for gid in 0..nsegs {
            let bb = g.ctx.append_basic_block(gn, "gnseg");
            cases.push((g.ctx.i64_type().const_int(gid as u64, false), bb));
            seg_bbs.push((gid, bb));
        }
        let _ = g.builder.build_switch(gidx, defbb, &cases);
        for (gid, bb) in seg_bbs {
            g.builder.position_at_end(bb);
            let fv = g.seg_fns[gid];
            let _ = g.builder.build_call(fv, &[gframe.into()], "gsc");
            let _ = g.builder.build_unconditional_branch(retbb);
        }
        g.builder.position_at_end(defbb);
        // 无效段号：视为结束
        let _ = g.builder.build_unconditional_branch(retbb);
        g.builder.position_at_end(retbb);
        let status = g.frame_get_i64(gframe, 1);
        let _ = g.builder.build_return(Some(&status));
    }

    // main 顶层也记录入口异常栈深度，供顶层 Return 恢复
    {
        g.builder.position_at_end(g.body_blk.unwrap());
        // 初始化模块级全局变量（先于主语句执行）
        let lets_snapshot: Vec<(String, crate::Expr)> = g.mod_lets.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for (name, e) in &lets_snapshot {
            let gvp = g.mod_globals.get(name).map(|gv| gv.as_pointer_value());
            if let Some(gvp) = gvp {
                let init = g.gen_expr(e)?;
                g.copy(gvp, init);
            }
        }
        let mdep = g.alloc(g.ctx.i64_type(), "__fn_depth__");
        let md0 = g.xj_load_depth();
        let _ = g.builder.build_store(mdep, md0);
        g.vars.insert("__fn_depth__".to_string(), mdep);
    }

    // pass2：生成 main 顶层语句（FnDef 就地生成函数体）
    for st in &ast {
        match st {
            Stmt::FnDef(name, params, _modes, body, _ret, _line) => {
                // 记住生成函数前的 main 插入块；函数体在独立函数中生成，
                // 结束后必须回到 main 的同一块（可能是 print/if/while 产生的末尾块，
                // 也可能就是 entry），不能回到已有 terminator 的 entry。
                let main_pos = g.builder.get_insert_block().unwrap();
                if let Err(ge) = g.gen_function(&name.clone(), params, body) {
                    eprintln!("[cg] gen_function {} ERR: {}", name, ge);
                }
                g.builder.position_at_end(main_pos);
            }
            Stmt::Class(_, _) => {
                // 已注册类 + 生成方法函数，顶层跳过
            }
            Stmt::ArenaDecl(_, _, _) => {
                // NexusFlow arena：codegen 内存模型暂不追踪，跳过
            }
            Stmt::Scope(body, _) => {
                // 作用域只影响变量生命周期；块内语句必须在 main 中实际执行
                for s in body { g.gen_stmt(s)?; }
            }
            Stmt::TideBlock(body, _) => {
                // 潮汐块：解释器侧落潮回收，codegen 侧无堆引用计数，块内语句照常执行
                for s in body { g.gen_stmt(s)?; }
            }
            Stmt::Ebb(_) => {
                // 手动落潮：codegen 侧按值/指针存储，无需显式回收，no-op
            }
            _ => {
                g.gen_stmt(st)?;
            }
        }
    }

    {
        // 先记录主逻辑末尾块（for_end 等），再处理 alloc 块收尾
        let main_end = g.builder.get_insert_block().unwrap();
        if let Some(ab) = g.entry {
            g.builder.position_at_end(ab);
            if g.builder.get_insert_block().unwrap().get_terminator().is_none() {
                if let Some(b) = g.body_blk {
                    let _ = g.builder.build_unconditional_branch(b);
                }
            }
        }
        g.builder.position_at_end(main_end);
        if main_end.get_terminator().is_none() {
            let _ = g.builder.build_return(Some(&ctx.i32_type().const_int(0, false)));
        }
    }

    eprintln!("[cg] obj phase");
    if let Err(e) = g.module.verify() { eprintln!("[cg] VERIFY ERR: {:?}", e); }

    Target::initialize_all(&InitializationConfig::default());
    let triple = TargetTriple::create("x86_64-pc-windows-gnu");
    let target = Target::from_triple(&triple).map_err(|e| format!("target: {}", e.to_string()))?;
    let machine = target
        .create_target_machine(&triple, "x86-64", "", OptimizationLevel::Default, RelocMode::PIC, CodeModel::Default)
        .ok_or("create_target_machine 失败")?;
    // LLVM 21 优化：opt.exe 子进程（进程隔离，规避 LLVMRunPasses 兼容问题）
    // pipeline: mem2reg+instcombine+simplifycfg+sroa+gvn+indvars+reassociate+adce
    {
        // 全模块兜底：任何无 terminator 的块 br 到第一个非 entry 块（entry 不得有 predecessor；
        // 孤立块不可达，opt 会删除）
        for f in g.module.get_functions() {
            let alt = f.get_basic_blocks().get(1).cloned();
            let mut fixed = 0usize;
            for (bidx, bb) in f.get_basic_blocks().into_iter().enumerate() {
                if bb.get_terminator().is_none() {
                    g.builder.position_at_end(bb);
                    if let Some(a) = alt {
                        // 候选块恰为自己（alt=block[1]，如无 body 块的 alloc）时 br 自己会生成死循环，
                        // 改用 unreachable 兜底（孤儿块本不可达；真实缺失由 gen_function 错误暴露）
                        if bidx != 1 {
                            let _ = g.builder.build_unconditional_branch(a);
                        } else {
                            let _ = g.builder.build_unreachable();
                        }
                        fixed += 1;
                    }
                }
            }
            if fixed > 0 { eprintln!("[cg] termfix {} blocks={} fixed={}", f.get_name().to_string_lossy(), f.count_basic_blocks(), fixed); }
        }
        let tmp_ll = std::env::temp_dir().join(format!("xc_opt_{}.ll", std::process::id()));
        let tmp_bc = std::env::temp_dir().join(format!("xc_opt_{}.bc", std::process::id()));
        let _ = g.module.print_to_file(tmp_ll.to_str().unwrap());
        if std::env::var("XLANG_KEEP_IR").is_ok() { let _ = std::fs::copy(&tmp_ll, "last_ir.ll"); }
        let prefix = std::env::var("LLVM_SYS_211_PREFIX").unwrap_or_default();
        let noopt = std::env::var("XLANG_NOOPT").is_ok();
        let opt_bin = if prefix.is_empty() {
            "opt".to_string()
        } else {
            format!("{}\\bin\\opt.exe", prefix)
        };
        // 默认管线 = 手挑标量 pass（编译快）；完整 O2（含内联，编译慢数倍）
        // 通过 XLANG_FULLOPT=1 显式开启，放在管线首位。
        let old_passes = "mem2reg,instcombine<no-verify-fixpoint>,simplifycfg,sroa,gvn,indvars,reassociate,adce";
        let mut pipelines = vec![old_passes.to_string()];
        if std::env::var("XLANG_FULLOPT").is_ok() {
            pipelines.insert(0, "default<O2>".to_string());
        }
        let mut applied = false;
        if !noopt {
            'outer: for pi in &pipelines {
                let mut tries = 0;
                while tries < 2 && !applied {
                    match std::process::Command::new(&opt_bin)
                        .arg(format!("-passes={}", pi))
                        .arg(&tmp_ll)
                        .arg("-o")
                        .arg(&tmp_bc)
                        .output()
                    {
                        Ok(out) if out.status.success() => {
                            match inkwell::module::Module::parse_bitcode_from_path(&tmp_bc, g.ctx) {
                                Ok(m) => {
                                    g.module = m;
                                    applied = true;
                                    eprintln!("[cg] opt done: {}", pi);
                                    break 'outer;
                                }
                                Err(e) => eprintln!("[cg] opt parse err: {:?}", e),
                            }
                        }
                        Ok(out) => eprintln!(
                            "[cg] opt try{} failed ({}): {}",
                            tries + 1,
                            pi,
                            String::from_utf8_lossy(&out.stderr)
                        ),
                        Err(e) => eprintln!("[cg] opt spawn err: {}", e),
                    }
                    tries += 1;
                }
            }
        }
        if !applied {
            eprintln!("[cg] WARN: LLVM opt failed all tries, emitting unoptimized IR");
        }
        let _ = std::fs::remove_file(&tmp_ll);
        let _ = std::fs::remove_file(&tmp_bc);
    }

    let obj = machine
        .write_to_memory_buffer(&g.module, FileType::Object)
        .map_err(|e| format!("object 生成失败: {:?}", e))?
        .as_slice()
        .to_vec();
    Ok(obj)
}

struct Gen<'ctx> {
    ctx: &'ctx Context,
    builder: Builder<'ctx>,
    xval_ty: StructType<'ctx>,
    printf: FunctionValue<'ctx>,
    module: inkwell::module::Module<'ctx>,
    vars: HashMap<String, PointerValue<'ctx>>,
    fns: HashMap<String, FunctionValue<'ctx>>,
    loop_stack: Vec<(inkwell::basic_block::BasicBlock<'ctx>, inkwell::basic_block::BasicBlock<'ctx>, PointerValue<'ctx>)>,
    mods: HashMap<String, Vec<(String, Vec<String>, Vec<Stmt>)>>,
    mod_consts: HashMap<String, Expr>,
    mod_names: HashMap<String, String>,
    cur_mod: Option<String>,
    classes: HashMap<String, ClassInfo>,
    var_class: HashMap<String, String>,
    cur_class: Option<String>,
    mod_classes: HashMap<String, Vec<crate::ClassDef>>,
    malloc: inkwell::values::FunctionValue<'ctx>,
    strlen: inkwell::values::FunctionValue<'ctx>,
    memcpy: inkwell::values::FunctionValue<'ctx>,
    strcmp: inkwell::values::FunctionValue<'ctx>,
    strstr: inkwell::values::FunctionValue<'ctx>,
    memcmp: inkwell::values::FunctionValue<'ctx>,
    exit: inkwell::values::FunctionValue<'ctx>,
    snprintf: inkwell::values::FunctionValue<'ctx>,
    dcopy: inkwell::values::FunctionValue<'ctx>, // __dcopy：dict/array 递归深拷贝
    fabs: inkwell::values::FunctionValue<'ctx>,
    getchar: inkwell::values::FunctionValue<'ctx>,
    strtoll: inkwell::values::FunctionValue<'ctx>,
    strtod: inkwell::values::FunctionValue<'ctx>,
    gsf: inkwell::values::FunctionValue<'ctx>,
    xdtoa: inkwell::values::FunctionValue<'ctx>,
    // ===== TideFlow static 模式：水位栈段 bump 运行时 =====
    wl_alloc: inkwell::values::FunctionValue<'ctx>,
    wl_rise: inkwell::values::FunctionValue<'ctx>,
    wl_fall: inkwell::values::FunctionValue<'ctx>,
    lambda_fn: HashMap<String, (inkwell::values::FunctionValue<'ctx>, Vec<(String, PointerValue<'ctx>)>)>,
    // 具名函数转发 thunk 缓存（sym → __fthunkN）
    fn_thunks: HashMap<String, inkwell::values::FunctionValue<'ctx>>,
    mod_lets: HashMap<String, crate::Expr>,
    mod_globals: HashMap<String, inkwell::values::GlobalValue<'ctx>>,
    last_lambda: Option<(inkwell::values::FunctionValue<'ctx>, Vec<(String, PointerValue<'ctx>)>)>,
    lambda_count: usize,
    entry: Option<inkwell::basic_block::BasicBlock<'ctx>>,
    body_blk: Option<inkwell::basic_block::BasicBlock<'ctx>>,
    // 异常运行时：_setjmp/longjmp 异常栈（对标解释器 ThrowMarker 跨栈冒泡）
    setjmp: FunctionValue<'ctx>,
    longjmp: FunctionValue<'ctx>,
    frameaddr: FunctionValue<'ctx>,
    xj_depth: inkwell::values::GlobalValue<'ctx>,
    xj_bufs: inkwell::values::GlobalValue<'ctx>,
    xj_vals: inkwell::values::GlobalValue<'ctx>,
    // 生成器：分段状态机（函数名 → 注册信息；分段函数表；next 分发器）
    gens: HashMap<String, GenReg>,
    gen_bodies: HashMap<String, (Vec<String>, Vec<crate::Stmt>)>,
    seg_fns: Vec<FunctionValue<'ctx>>,
    gen_next: Option<FunctionValue<'ctx>>,
    seg_total: usize, // 已注册的全局分段计数
}

impl<'ctx> Gen<'ctx> {
    fn xval_ptr(&self) -> inkwell::types::PointerType<'ctx> {
        self.xval_ty.ptr_type(inkwell::AddressSpace::from(0))
    }
    /// 沿继承链取字段索引（对标解释器 build_field_index：父类字段在前，先到先得）
    fn field_index(&self, cname: &str, fname: &str) -> Option<u64> {
        let mut cur = Some(cname.to_string());
        while let Some(cn) = cur {
            if let Some(ci) = self.classes.get(&cn) {
                if let Some(pos) = ci.fields.iter().position(|f| f == fname) { return Some(pos as u64); }
                cur = ci.superclass.clone();
            } else { return None; }
        }
        None
    }
    /// 沿继承链解析方法符号 cls__类__方法（对标解释器 find_method）
    fn method_sym(&self, cname: &str, mname: &str) -> Option<String> {
        let mut cur = Some(cname.to_string());
        while let Some(cn) = cur {
            let sym = format!("cls__{}__{}", cn.replace("::", "__"), mname);
            if self.fns.contains_key(&sym) { return Some(sym); }
            cur = self.classes.get(&cn).and_then(|ci| ci.superclass.clone());
        }
        None
    }
    fn gep(&self, ptr: PointerValue<'ctx>, idx: u32) -> PointerValue<'ctx> {
        self.builder.build_struct_gep(self.xval_ty, ptr, idx, "f").unwrap()
    }
    // ===== 异常栈辅助（try/throw/catch）=====
    fn xj_load_depth(&self) -> IntValue<'ctx> {
        let p = self.xj_depth.as_pointer_value();
        self.builder.build_load(self.ctx.i64_type(), p, "xj_depth").unwrap().into_int_value()
    }
    fn xj_store_depth(&self, v: IntValue<'ctx>) {
        let _ = self.builder.build_store(self.xj_depth.as_pointer_value(), v);
    }
    /// 按动态下标取 xj_bufs[i]（[64 x i64] 元素，512B）的指针
    /// GEP 首个下标步进整个 pointee 的大小：[idx] 单下标 = idx×32768（越界）；
    /// 必须 [0, idx] 双下标 = idx×512（与 xj_val_ptr 的 [0, idx] 同理）。
    fn xj_buf_ptr(&self, idx: IntValue<'ctx>) -> PointerValue<'ctx> {
        let z = self.ctx.i64_type().const_int(0, false);
        let ty = self.xj_bufs.get_value_type().into_array_type();
        unsafe {
            self.builder.build_in_bounds_gep(ty, self.xj_bufs.as_pointer_value(), &[z, idx], "xj_buf").unwrap()
        }
    }
    /// 按动态下标取 xj_vals[i]（xval 元素）的指针
    fn xj_val_ptr(&self, idx: IntValue<'ctx>) -> PointerValue<'ctx> {
        let z = self.ctx.i64_type().const_int(0, false);
        let ty = self.xj_vals.get_value_type().into_array_type();
        unsafe {
            self.builder.build_in_bounds_gep(ty, self.xj_vals.as_pointer_value(), &[z, idx], "xj_val").unwrap()
        }
    }
    // ===== 生成器辅助（分段状态机）=====
    // 帧 = xval 数组：[0]=段号(i64) [1]=状态(i64: 0=已产出/1=结束) [2]=产出值 [3..]=变量槽
    fn frame_elem(&self, frame: PointerValue<'ctx>, i: u64) -> PointerValue<'ctx> {
        unsafe {
            self.builder.build_gep(self.xval_ty, frame, &[self.ctx.i64_type().const_int(i, false)], "fe").unwrap()
        }
    }
    fn frame_set_i64(&self, frame: PointerValue<'ctx>, i: u64, v: IntValue<'ctx>) {
        let _ = self.builder.build_store(self.gep(self.frame_elem(frame, i), 1), v);
    }
    fn frame_get_i64(&self, frame: PointerValue<'ctx>, i: u64) -> IntValue<'ctx> {
        self.builder.build_load(self.ctx.i64_type(), self.gep(self.frame_elem(frame, i), 1), "fg").unwrap().into_int_value()
    }
    /// 生成器对象创建：求值参数写入帧槽，帧初始化为第 0 段
    fn gen_generator_new(&mut self, slot: PointerValue<'ctx>, key: &str, args: &[Expr]) -> Result<(), String> {
        let reg = self.gens.get(key).cloned().ok_or_else(|| format!("非生成器函数: {}", key))?;
        if args.len() != reg.params.len() {
            return Err(format!("生成器 {} 参数数量不匹配：期望 {} 个，实际 {} 个", key, reg.params.len(), args.len()));
        }
        let n = (3 + reg.slots.len()) as u64;
        let sz = self.xval_ty.size_of().unwrap().get_zero_extended_constant().unwrap_or(32);
        let raw = self.builder.build_call(self.malloc, &[self.ctx.i64_type().const_int(n * sz, false).into()], "gf").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let frame = self.builder.build_pointer_cast(raw, self.xval_ptr(), "gfc").unwrap();
        self.frame_set_i64(frame, 0, self.ctx.i64_type().const_int(reg.seg_base as u64, false));
        self.frame_set_i64(frame, 1, self.ctx.i64_type().const_int(0, false));
        self.set_int(self.frame_elem(frame, 2), 0);
        for (i, a) in args.iter().enumerate() {
            let av = self.gen_expr(a)?;
            self.copy(self.frame_elem(frame, 3 + i as u64), av);
        }
        self.set_int(slot, T_GENERATOR);
        let _ = self.builder.build_store(self.gep(slot, 3), frame);
        Ok(())
    }
    /// 推进生成器：调 __gen_next，按状态取产出值或哨兵 0（对标 generator_next_val + next()）
    fn gen_call_next(&mut self, slot: PointerValue<'ctx>, frame: PointerValue<'ctx>) {
        let gen_next = self.gen_next.unwrap();
        let st = self.builder.build_call(gen_next, &[frame.into()], "gn").unwrap().try_as_basic_value().basic().unwrap().into_int_value();
        let has = self.builder.build_int_compare(IntPredicate::EQ, st, self.ctx.i64_type().const_int(0, false), "gnh").unwrap();
        let parent = self.builder.get_insert_block().unwrap();
        let fnv = parent.get_parent().unwrap();
        let hb = self.ctx.append_basic_block(fnv, "gnh_b");
        let db = self.ctx.append_basic_block(fnv, "gnd_b");
        let mb = self.ctx.append_basic_block(fnv, "gnm_b");
        let _ = self.builder.build_conditional_branch(has, hb, db);
        self.builder.position_at_end(hb);
        self.copy(slot, self.frame_elem(frame, 2));
        let _ = self.builder.build_unconditional_branch(mb);
        self.builder.position_at_end(db);
        self.set_int(slot, 0);
        let _ = self.builder.build_unconditional_branch(mb);
        self.builder.position_at_end(mb);
    }
    // 所有 alloca 提升到当前函数 entry（避免循环体内 alloca 每次迭代消耗栈）
    fn alloc<T: Into<inkwell::types::BasicTypeEnum<'ctx>>>(
        &self,
        ty: T,
        name: &str,
    ) -> PointerValue<'ctx> {
        if let Some(e) = self.entry {
            let cur = self.builder.get_insert_block().unwrap();
            self.builder.position_at_end(e);
            let p = self.builder.build_alloca(ty.into(), name).unwrap();
            self.builder.position_at_end(cur);
            p
        } else {
            self.builder.build_alloca(ty.into(), name).unwrap()
        }
    }
    fn set_int(&self, slot: PointerValue<'ctx>, n: i64) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_INT as u64, false));
        let _ = self.builder.build_store(self.gep(slot, 1), self.ctx.i64_type().const_int(n as u64, false));
        let _ = self.builder.build_store(self.gep(slot, 2), self.ctx.f64_type().const_float(0.0));
        let _ = self.builder.build_store(self.gep(slot, 3), self.null_ptr());
    }
    fn set_int64(&self, slot: PointerValue<'ctx>, n: IntValue<'ctx>) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_INT64 as u64, false));
        let _ = self.builder.build_store(self.gep(slot, 1), n);
    }
    /// 存算术结果：任一操作数为 Int64 时保留 64 位，否则按解释器 Int(i32) 语义回绕
    fn store_int_result(&self, slot: PointerValue<'ctx>, r: IntValue<'ctx>, is64: IntValue<'ctx>) {
        let t32 = self.builder.build_int_truncate(r, self.ctx.i32_type(), "wr32").unwrap();
        let sx = self.builder.build_int_s_extend(t32, self.ctx.i64_type(), "wrsx").unwrap();
        let r2 = self.builder.build_select(is64, r, sx, "wrsel").unwrap().into_int_value();
        let tag = self.builder.build_select(is64,
            self.ctx.i32_type().const_int(T_INT64 as u64, false),
            self.ctx.i32_type().const_int(T_INT as u64, false), "wrtag").unwrap();
        let _ = self.builder.build_store(self.gep(slot, 0), tag);
        let _ = self.builder.build_store(self.gep(slot, 1), r2);
    }
    fn set_int_value(&self, slot: PointerValue<'ctx>, n: IntValue<'ctx>) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_INT as u64, false));
        let _ = self.builder.build_store(self.gep(slot, 1), n);
    }
    fn set_float(&self, slot: PointerValue<'ctx>, f: f64) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_FLOAT as u64, false));
        let _ = self.builder.build_store(self.gep(slot, 1), self.ctx.i64_type().const_int(0, false));
        let _ = self.builder.build_store(self.gep(slot, 2), self.ctx.f64_type().const_float(f));
        let _ = self.builder.build_store(self.gep(slot, 3), self.null_ptr());
    }
    fn set_str(&self, slot: PointerValue<'ctx>, s: &str) {
        let gp = self.builder.build_global_string_ptr(s, "str").unwrap();
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_STR as u64, false));
        let _ = self.builder.build_store(self.gep(slot, 1), self.ctx.i64_type().const_int(0, false));
        let _ = self.builder.build_store(self.gep(slot, 2), self.ctx.f64_type().const_float(0.0));
        let _ = self.builder.build_store(self.gep(slot, 3), gp.as_pointer_value());
    }
    fn set_str_ptr(&self, slot: PointerValue<'ctx>, p: PointerValue<'ctx>) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_STR as u64, false));
        let _ = self.builder.build_store(self.gep(slot, 1), self.ctx.i64_type().const_int(0, false));
        let _ = self.builder.build_store(self.gep(slot, 2), self.ctx.f64_type().const_float(0.0));
        let _ = self.builder.build_store(self.gep(slot, 3), p);
    }
    fn set_bool(&self, slot: PointerValue<'ctx>, b: bool) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_BOOL as u64, false));
        let _ = self.builder.build_store(self.gep(slot, 1), self.ctx.i64_type().const_int(if b {1} else {0}, false));
        let _ = self.builder.build_store(self.gep(slot, 2), self.ctx.f64_type().const_float(0.0));
        let _ = self.builder.build_store(self.gep(slot, 3), self.null_ptr());
    }
    fn set_array(&self, slot: PointerValue<'ctx>, ptr: PointerValue<'ctx>, len: inkwell::values::IntValue<'ctx>) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_ARRAY as u64, false));
        let _ = self.builder.build_store(self.gep(slot, 1), len);
        let _ = self.builder.build_store(self.gep(slot, 2), self.ctx.f64_type().const_float(0.0));
        let _ = self.builder.build_store(self.gep(slot, 3), ptr);
    }
    fn null_ptr(&self) -> inkwell::values::PointerValue<'ctx> {
        self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).const_null()
    }
    fn tag(&self, ptr: PointerValue<'ctx>) -> IntValue<'ctx> {
        self.builder.build_load(self.ctx.i32_type(), self.gep(ptr, 0), "tag").unwrap().into_int_value()
    }
    fn load_i(&self, ptr: PointerValue<'ctx>) -> IntValue<'ctx> {
        self.builder.build_load(self.ctx.i64_type(), self.gep(ptr, 1), "i").unwrap().into_int_value()
    }
    fn load_f(&self, ptr: PointerValue<'ctx>) -> FloatValue<'ctx> {
        self.builder.build_load(self.ctx.f64_type(), self.gep(ptr, 2), "f").unwrap().into_float_value()
    }
    fn load_p(&self, ptr: PointerValue<'ctx>) -> PointerValue<'ctx> {
        self.builder.build_load(self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), self.gep(ptr, 3), "p").unwrap().into_pointer_value()
    }
    /// 下标赋值目标解析：返回容器 XVal 的槽位指针（不做值拷贝，保证写入落到原容器）。
    /// Ident → 变量槽；嵌套 Index → 父容器内条目地址（运行时按 dict/array 分派）。
    // ===== 主文件全局提升：扫描函数体引用的裸标识符（读 + 赋值目标 + 容器链基底） =====
    fn scan_stmt_ids(st: &crate::Stmt, out: &mut HashSet<String>) {
        match st {
            crate::Stmt::Let(_, e, _) | crate::Stmt::Const(_, e, _) | crate::Stmt::Expr(e, _) => Self::scan_expr_ids(e, out),
            crate::Stmt::Return(Some(e), _) => Self::scan_expr_ids(e, out),
            crate::Stmt::Yield(e, _) => Self::scan_expr_ids(&e, out),
            crate::Stmt::Throw(e, _) => Self::scan_expr_ids(&**e, out),
            crate::Stmt::Print(a, _) => { for x in a { Self::scan_expr_ids(x, out); } }
            crate::Stmt::If(c, t, el, els, _) => {
                Self::scan_expr_ids(c, out);
                for b in t { Self::scan_stmt_ids(b, out); }
                for (c2, b) in el { Self::scan_expr_ids(c2, out); for x in b { Self::scan_stmt_ids(x, out); } }
                for x in els { Self::scan_stmt_ids(x, out); }
            }
            crate::Stmt::While(c, b, _) => { Self::scan_expr_ids(c, out); for x in b { Self::scan_stmt_ids(x, out); } }
            crate::Stmt::For(_, it, en, b, _) => {
                Self::scan_expr_ids(it, out); Self::scan_expr_ids(en, out);
                for x in b { Self::scan_stmt_ids(x, out); }
            }
            crate::Stmt::Try { body, handler, .. } => {
                for x in body { Self::scan_stmt_ids(x, out); }
                for x in handler { Self::scan_stmt_ids(x, out); }
            }
            crate::Stmt::UnsafeBlock(b, _) | crate::Stmt::Scope(b, _) | crate::Stmt::TideBlock(b, _) => {
                for x in b { Self::scan_stmt_ids(x, out); }
            }
            crate::Stmt::Class(def, _) => {
                if let Some(f) = &def.constructor { for x in &f.body { Self::scan_stmt_ids(x, out); } }
                for (_k, f) in &def.methods { for x in &f.body { Self::scan_stmt_ids(x, out); } }
            }
            crate::Stmt::FnDef(_, params, _, body, _, _) => {
                // 函数体内引用的裸名也要收集，否则仅被函数体读写的顶层 let 不会被提升为全局，
                // 函数内赋值时报「变量未定义」（曾致 calc.x 编译产物挂起）
                let _ = params;
                for x in body { Self::scan_stmt_ids(x, out); }
            }
            _ => {}
        }
    }

    fn scan_expr_ids(e: &crate::Expr, out: &mut HashSet<String>) {
        match e {
            crate::Expr::Ident(id, _) => { out.insert(interner().lookup(*id)); }
            crate::Expr::Call(n, args, _) => {
                // 方法链基底（history.push(...)）取首段；纯函数名被 top_lets 交集自然滤掉
                if let Some(base) = n.split('.').next() {
                    if !base.contains("::") && !base.is_empty() { out.insert(base.to_string()); }
                }
                for a in args { Self::scan_expr_ids(a, out); }
            }
            crate::Expr::Assign(id, v, _) => { out.insert(interner().lookup(*id)); Self::scan_expr_ids(v, out); }
            crate::Expr::IndexAssign(a, i, v, _) => { Self::scan_expr_ids(a, out); Self::scan_expr_ids(i, out); Self::scan_expr_ids(v, out); }
            crate::Expr::Index(a, i, _) => { Self::scan_expr_ids(a, out); Self::scan_expr_ids(i, out); }
            crate::Expr::BinOp(a, _, b, _) => { Self::scan_expr_ids(a, out); Self::scan_expr_ids(b, out); }
            crate::Expr::Neg(x, _) | crate::Expr::Not(x, _) | crate::Expr::BitNot(x, _) | crate::Expr::Deref(x, _)
            | crate::Expr::AddrOf(x, _) | crate::Expr::RawAddr(x, _) | crate::Expr::AddrOfMut(x, _)
            | crate::Expr::WeakRef(x, _) | crate::Expr::Cast(x, _, _) | crate::Expr::Anchor(x, _, _) => Self::scan_expr_ids(x, out),
            crate::Expr::DerefAssign(t, v, _) => { Self::scan_expr_ids(t, out); Self::scan_expr_ids(v, out); }
            crate::Expr::Member(obj, _, _) | crate::Expr::PrivateMember(obj, _, _) => Self::scan_expr_ids(obj, out),
            crate::Expr::MemberAssign(obj, _, v, _) | crate::Expr::PrivateMemberAssign(obj, _, v, _) => {
                Self::scan_expr_ids(obj, out); Self::scan_expr_ids(v, out);
            }
            crate::Expr::MethodCall(obj, _, args, _) => {
                Self::scan_expr_ids(obj, out);
                for a in args { Self::scan_expr_ids(a, out); }
            }
            crate::Expr::Array(els, _) => { for x in els { Self::scan_expr_ids(x, out); } }
            crate::Expr::Dict(pairs, _) => { for (_, x) in pairs { Self::scan_expr_ids(x, out); } }
            crate::Expr::Match(sub, arms, _) => {
                Self::scan_expr_ids(sub, out);
                for (_, b) in arms { Self::scan_expr_ids(b, out); }
            }
            crate::Expr::Range(l, r, _) => { Self::scan_expr_ids(l, out); Self::scan_expr_ids(r, out); }
            crate::Expr::NewArena(inner, _, args, _) => {
                Self::scan_expr_ids(inner, out);
                for a in args { Self::scan_expr_ids(a, out); }
            }
            crate::Expr::Move(id, _) => { out.insert(interner().lookup(*id)); }
            _ => {}
        }
    }

    fn resolve_container_ptr(&mut self, e: &Expr) -> Result<PointerValue<'ctx>, String> {
        match e {
            Expr::Ident(id, _) => {
                let name = interner().lookup(*id);
                if let Some(v) = self.vars.get(&name).cloned() { return Ok(v); }
                // 主文件提升全局：函数内 arr[i] / arr.push() 的容器解析回退
                if let Some(gv) = self.mod_globals.get(&name) { return Ok(gv.as_pointer_value()); }
                return Err(format!("变量未定义: {}", name));
            }
            Expr::Index(cont, idx, _) => {
                let inner = self.resolve_container_ptr(cont)?;
                let iv = self.gen_expr(idx)?;
                let it = self.tag(inner);
                let isd = self.builder.build_int_compare(IntPredicate::EQ, it, self.ctx.i32_type().const_int(T_DICT as u64, false), "rcpd").unwrap();
                let isa = self.builder.build_int_compare(IntPredicate::EQ, it, self.ctx.i32_type().const_int(T_ARRAY as u64, false), "rcpa").unwrap();
                let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let res = self.alloc(self.xval_ptr(), "rcpr");
                let d_bb = self.ctx.append_basic_block(parent, "rcpd2");
                let achk = self.ctx.append_basic_block(parent, "rcpak");
                let a_bb = self.ctx.append_basic_block(parent, "rcpa2");
                let e_bb = self.ctx.append_basic_block(parent, "rcpe");
                let merge = self.ctx.append_basic_block(parent, "rcpm");
                let _ = self.builder.build_conditional_branch(isd, d_bb, achk);
                self.builder.position_at_end(achk);
                let _ = self.builder.build_conditional_branch(isa, a_bb, e_bb);
                // dict：dict_find 取条目值地址；缺中间键 → 报错退出（对标解释器 panic）
                self.builder.position_at_end(d_bb);
                {
                    let dp = self.load_p(inner);
                    let key = self.load_p(iv);
                    let vp = self.dict_find(dp, key);
                    let isn = self.builder.build_is_null(vp, "rcpn").unwrap();
                    let f_bb = self.ctx.append_basic_block(parent, "rcpf");
                    let n_bb = self.ctx.append_basic_block(parent, "rcpn2");
                    let _ = self.builder.build_conditional_branch(isn, f_bb, n_bb);
                    self.builder.position_at_end(f_bb);
                    {
                        let msg = self.builder.build_global_string_ptr("Error: 字典没有键 %s\n", "rcpf2").unwrap();
                        let _ = self.builder.build_call(self.printf, &[msg.as_pointer_value().into(), key.into()], "rcpf3");
                        let _ = self.builder.build_call(self.exit, &[self.ctx.i32_type().const_int(1, false).into()], "rcpf4");
                        let _ = self.builder.build_unreachable();
                    }
                    self.builder.position_at_end(n_bb);
                    {
                        let vpx = self.builder.build_pointer_cast(vp, self.xval_ptr(), "rcpv").unwrap();
                        let _ = self.builder.build_store(res, vpx);
                        let _ = self.builder.build_unconditional_branch(merge);
                    }
                }
                // array：元素地址（与读取路径一致，不做越界检查）
                self.builder.position_at_end(a_bb);
                {
                    let ap = self.load_p(inner);
                    let arrp = self.builder.build_pointer_cast(ap, self.xval_ptr(), "rcpa3").unwrap();
                    let ii = self.load_i(iv);
                    let el = unsafe { self.builder.build_gep(self.xval_ty, arrp, &[ii], "rcpel") }.unwrap();
                    let _ = self.builder.build_store(res, el);
                    let _ = self.builder.build_unconditional_branch(merge);
                }
                self.builder.position_at_end(e_bb);
                {
                    let msg = self.builder.build_global_string_ptr("Error: 下标赋值目标必须是数组或字典\n", "rcpe2").unwrap();
                    let _ = self.builder.build_call(self.printf, &[msg.as_pointer_value().into()], "rcpe3");
                    let _ = self.builder.build_call(self.exit, &[self.ctx.i32_type().const_int(1, false).into()], "rcpe4");
                    let _ = self.builder.build_unreachable();
                }
                self.builder.position_at_end(merge);
                let p = self.builder.build_load(self.xval_ptr(), res, "rcpr2").unwrap().into_pointer_value();
                Ok(p)
            }
            _ => Err("赋值目标不支持下标".to_string()),
        }
    }
    fn copy(&self, dst: PointerValue<'ctx>, src: PointerValue<'ctx>) {
        // 容器值语义：dict/array 拷贝走 __dcopy 深拷贝（对标解释器 CoW 的可观察行为：
        // 任何持有者写入都不影响其他别名）；标量仍按位拷贝。
        // copy 在块中间被调用，此处分派会终结当前块——后续指令自然落入合并块，
        // 分派前定义的值支配两条路径与合并块，SSA 无需 phi。
        let tg = self.builder.build_load(self.ctx.i32_type(), self.gep(src,0), "c0").unwrap().into_int_value();
        let isd = self.builder.build_int_compare(IntPredicate::EQ, tg, self.ctx.i32_type().const_int(T_DICT as u64, false), "cpd").unwrap();
        let isa = self.builder.build_int_compare(IntPredicate::EQ, tg, self.ctx.i32_type().const_int(T_ARRAY as u64, false), "cpa").unwrap();
        let iscont = self.builder.build_or(isd, isa, "cpc").unwrap();
        let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
        let deep_bb = self.ctx.append_basic_block(parent, "cpdeep");
        let scal_bb = self.ctx.append_basic_block(parent, "cpscal");
        let merge = self.ctx.append_basic_block(parent, "cpm");
        let _ = self.builder.build_conditional_branch(iscont, deep_bb, scal_bb);
        self.builder.position_at_end(deep_bb);
        {
            // 源可能指向已返回被调函数的栈帧；深拷贝是 call，会覆盖该帧。
            // 先把源 32 字节浅拷到调用者帧的 dst（稳定），再深拷贝 dst，避免读取被覆盖的源栈内存。
            let _ = self.builder.build_store(self.gep(dst,0), tg);
            let ii1 = self.builder.build_load(self.ctx.i64_type(), self.gep(src,1), "c1").unwrap();
            let _ = self.builder.build_store(self.gep(dst,1), ii1);
            let ff1 = self.builder.build_load(self.ctx.f64_type(), self.gep(src,2), "c2").unwrap();
            let _ = self.builder.build_store(self.gep(dst,2), ff1);
            let pp1 = self.builder.build_load(self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), self.gep(src,3), "c3").unwrap();
            let _ = self.builder.build_store(self.gep(dst,3), pp1);
            let nv = self.builder.build_call(self.dcopy, &[dst.into()], "cpn").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
            let ntg = self.builder.build_load(self.ctx.i32_type(), self.gep(nv,0), "cpn0").unwrap();
            let _ = self.builder.build_store(self.gep(dst,0), ntg);
            let nii = self.builder.build_load(self.ctx.i64_type(), self.gep(nv,1), "cpn1").unwrap();
            let _ = self.builder.build_store(self.gep(dst,1), nii);
            let nff = self.builder.build_load(self.ctx.f64_type(), self.gep(nv,2), "cpn2").unwrap();
            let _ = self.builder.build_store(self.gep(dst,2), nff);
            let npp = self.builder.build_load(self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), self.gep(nv,3), "cpn3").unwrap();
            let _ = self.builder.build_store(self.gep(dst,3), npp);
            let _ = self.builder.build_unconditional_branch(merge);
        }
        self.builder.position_at_end(scal_bb);
        {
            let _ = self.builder.build_store(self.gep(dst,0), tg);
            let ii = self.builder.build_load(self.ctx.i64_type(), self.gep(src,1), "c1").unwrap();
            let _ = self.builder.build_store(self.gep(dst,1), ii);
            let ff = self.builder.build_load(self.ctx.f64_type(), self.gep(src,2), "c2").unwrap();
            let _ = self.builder.build_store(self.gep(dst,2), ff);
            let pp = self.builder.build_load(self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), self.gep(src,3), "c3").unwrap();
            let _ = self.builder.build_store(self.gep(dst,3), pp);
            let _ = self.builder.build_unconditional_branch(merge);
        }
        self.builder.position_at_end(merge);
    }
    fn to_f64(&self, ptr: PointerValue<'ctx>) -> FloatValue<'ctx> {
        let tag = self.tag(ptr);
        let is_f = self.builder.build_int_compare(IntPredicate::EQ, tag, self.ctx.i32_type().const_int(T_FLOAT as u64, false), "isf").unwrap();
        let intv = self.load_i(ptr);
        let fv = self.builder.build_signed_int_to_float(intv, self.ctx.f64_type(), "itof").unwrap();
        let real_f = self.load_f(ptr);
        self.builder.build_select(is_f, real_f, fv, "num").unwrap().into_float_value()
    }
    fn to_bool_i1(&self, ptr: PointerValue<'ctx>) -> IntValue<'ctx> {
        let fv = self.to_f64(ptr);
        self.builder.build_float_compare(FloatPredicate::ONE, fv, self.ctx.f64_type().const_float(0.0), "c").unwrap()
    }
    // 运行时完整真值判断（对标解释器 truthy）：字符串按 strlen、数组按 len、dict 按条目数、其余按数值非零
    fn truthy_i1(&mut self, ptr: PointerValue<'ctx>) -> IntValue<'ctx> {
        let i64t = self.ctx.i64_type();
        let at = self.tag(ptr);
        let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
        let chk_s = self.ctx.append_basic_block(parent, "trs");
        let sb = self.ctx.append_basic_block(parent, "trsb");
        let chk_a = self.ctx.append_basic_block(parent, "tra");
        let ab = self.ctx.append_basic_block(parent, "trab");
        let chk_d = self.ctx.append_basic_block(parent, "trd");
        let db = self.ctx.append_basic_block(parent, "trdb");
        let ob = self.ctx.append_basic_block(parent, "trob");
        let mg = self.ctx.append_basic_block(parent, "trm");
        let b1t = self.ctx.bool_type();
        let is_s = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_STR as u64, false), "trst").unwrap();
        let _ = self.builder.build_conditional_branch(is_s, sb, chk_a);
        self.builder.position_at_end(sb);
        let r_s = {
            let p = self.load_p(ptr);
            let l = self.builder.build_call(self.strlen, &[p.into()], "trsl").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
            self.builder.build_int_compare(IntPredicate::SGT, l, i64t.const_int(0, false), "trsg").unwrap()
        };
        let _ = self.builder.build_unconditional_branch(mg);
        self.builder.position_at_end(chk_a);
        let is_a = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_ARRAY as u64, false), "trat").unwrap();
        let _ = self.builder.build_conditional_branch(is_a, ab, chk_d);
        self.builder.position_at_end(ab);
        let r_a = {
            let n = self.load_i(ptr); // 数组 len 存 i64 字段
            self.builder.build_int_compare(IntPredicate::SGT, n, i64t.const_int(0, false), "trag").unwrap()
        };
        let _ = self.builder.build_unconditional_branch(mg);
        self.builder.position_at_end(chk_d);
        let is_d = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(6, false), "trdt").unwrap();
        let _ = self.builder.build_conditional_branch(is_d, db, ob);
        self.builder.position_at_end(db);
        let r_d = {
            // dict：ptr 字段指向缓冲，[0] 为条目数
            let dp = self.builder.build_load(self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), self.gep(ptr, 3), "trdp").unwrap().into_pointer_value();
            let cnt = self.builder.build_load(i64t, dp, "trdc").unwrap().into_int_value();
            self.builder.build_int_compare(IntPredicate::SGT, cnt, i64t.const_int(0, false), "trdg").unwrap()
        };
        let _ = self.builder.build_unconditional_branch(mg);
        self.builder.position_at_end(ob);
        let r_o = self.to_bool_i1(ptr);
        let _ = self.builder.build_unconditional_branch(mg);
        self.builder.position_at_end(mg);
        let r = self.builder.build_phi(b1t, "trphi").unwrap();
        r.add_incoming(&[(&r_s, sb), (&r_a, ab), (&r_d, db), (&r_o, ob)]);
        r.as_basic_value().into_int_value()
    }

    fn expr_class(&self, obj: &Expr) -> Result<String, String> {
        match obj {
            Expr::Ident(n, _) => {
                let name = interner().lookup(*n);
                if name == "self" {
                    self.cur_class.clone().ok_or_else(|| "self 在类外使用".to_string())
                } else {
                    self.var_class.get(&name).cloned().ok_or_else(|| format!("变量 {} 非类实例", name))
                }
            }
            _ => Err("仅支持 self 或 let 绑定的类实例字段/方法".to_string()),
        }
    }

    fn gen_function(&mut self, name: &str, params: &[String], body: &[Stmt]) -> Result<(), String> {
        // 静态潮汐：编译期逃逸分析报告（XLANG_TIDE_MODE=static + XLANG_TIDE_DEBUG）
        tide_escape_report(name, body);
        let fv = self.fns.get(name).cloned().ok_or_else(|| format!("函数未声明: {}", name))?;
        let entry = self.ctx.append_basic_block(fv, "entry");
        let alloc_blk = self.ctx.append_basic_block(fv, "alloc");
        let fbody = self.ctx.append_basic_block(fv, "body");
        self.builder.position_at_end(entry);
        let _ = self.builder.build_unconditional_branch(alloc_blk);
        self.builder.position_at_end(alloc_blk);
        let saved_entry = self.entry;
        self.entry = Some(alloc_blk);
        let saved_body = self.body_blk;
        self.body_blk = Some(fbody);
        self.builder.position_at_end(fbody);
        // 记录函数入口异常栈深度，供 Return 恢复
        let fdep = self.alloc(self.ctx.i64_type(), "__fn_depth__");
        let fd0 = self.xj_load_depth();
        let _ = self.builder.build_store(fdep, fd0);
        let result = self.alloc(self.xval_ty, "res");
        self.set_int(result, 0);
        self.vars.clear();
        self.vars.insert("__fn_depth__".to_string(), fdep);
        for (i, pn) in params.iter().enumerate() {
            let param_val = fv.get_nth_param(i as u32).unwrap_or_else(|| panic!("gen_function {}: 参数 {} 缺失（符号冲突/参数数不符，fv参数量={}）", name, pn, fv.count_params()));
            let pv = param_val.into_pointer_value();
            self.vars.insert(pn.clone(), pv);
        }
        let blen = body.len();
        for (i, st) in body.iter().enumerate() {
            // 前一句已终止（return/yield/throw）：后续语句不可达，开新块继续生成，避免双 terminator
            let cur = self.builder.get_insert_block().unwrap();
            if cur.get_terminator().is_some() {
                let nbb = self.ctx.append_basic_block(fv, "after_ret");
                self.builder.position_at_end(nbb);
            }
            let r = if i + 1 == blen {
                if let Stmt::Expr(e, _) = st {
                    // 尾表达式：求值到 result（函数/方法隐式返回）
                    self.fill_expr(result, e)
                } else if let Stmt::If(c, t, el, els, _) = st {
                    // 尾 if：then/else 分支尾表达式写入 result
                    self.gen_tail_if(result, c, &t[..], &el[..], &els[..])
                } else {
                    self.gen_stmt(st)
                }
            } else {
                self.gen_stmt(st)
            };
            if let Err(e) = r {
                // 兜底：先补 ret 保持函数完整（LLVM verify 不崩），再传播错误
                let cur = self.builder.get_insert_block().unwrap();
                if cur.get_terminator().is_none() {
                    let _ = self.builder.build_return(Some(&result));
                }
                // alloc 块同样要收尾（错误可能发生在 body 首句前，alloc 一直开放）
                if let Some(ab) = self.entry {
                    self.builder.position_at_end(ab);
                    if self.builder.get_insert_block().unwrap().get_terminator().is_none() {
                        if let Some(b) = self.body_blk {
                            let _ = self.builder.build_unconditional_branch(b);
                        } else {
                            let _ = self.builder.build_return(Some(&result));
                        }
                    }
                }
                // 与成功路径一致：所有无 terminator 的块补隐式 ret
                for bb in fv.get_basic_blocks() {
                    self.builder.position_at_end(bb);
                    if bb.get_terminator().is_none() {
                        let _ = self.builder.build_return(Some(&result));
                    }
                }
                self.entry = saved_entry;
                self.body_blk = saved_body;
                return Err(e);
            }
        }
        {
            // alloc 块收尾：补 br body（alloc 块一直开放到函数体结束）
            if let Some(ab) = self.entry {
                self.builder.position_at_end(ab);
                if self.builder.get_insert_block().unwrap().get_terminator().is_none() {
                    if let Some(b) = self.body_blk {
                        let _ = self.builder.build_unconditional_branch(b);
                    }
                }
            }
        }
        {
            // 兜底：函数内每个无 terminator 的 block 补隐式 ret（防止 LLVM verify 失败）
            let nblocks = fv.count_basic_blocks();
            let mut fixed = 0usize;
            for bb in fv.get_basic_blocks() {
                self.builder.position_at_end(bb);
                if bb.get_terminator().is_none() {
                    let _ = self.builder.build_return(Some(&result));
                    fixed += 1;
                }
            }
            if fixed > 0 { eprintln!("[cg] fnret {} blocks={} fixed={}", name, nblocks, fixed); }
        }
        self.entry = saved_entry;
        self.body_blk = saved_body;
        self.loop_stack.clear();
        Ok(())
    }

    fn gen_block_tail(&mut self, result: PointerValue<'ctx>, body: &[Stmt]) -> Result<(), String> {
        let blen = body.len();
        for (i, st) in body.iter().enumerate() {
            if i + 1 == blen {
                match st {
                    Stmt::Expr(e, _) => { self.fill_expr(result, e)?; return Ok(()); }
                    Stmt::If(c, t, el, els, _) => { return self.gen_tail_if(result, c, &t[..], &el[..], &els[..]); }
                    _ => {}
                }
            }
            self.gen_stmt(st)?;
        }
        Ok(())
    }

    fn gen_tail_if(&mut self, result: PointerValue<'ctx>, cond: &Expr, then: &[Stmt], elifs: &[(Expr, Vec<Stmt>)], els: &[Stmt]) -> Result<(), String> {
        let parent = self.builder.get_insert_block().unwrap();
        let fnv = parent.get_parent().unwrap();
        let then_bb = self.ctx.append_basic_block(fnv, "tti");
        let else_bb = self.ctx.append_basic_block(fnv, "tte");
        let merge_bb = self.ctx.append_basic_block(fnv, "ttm");
        let cc = self.gen_expr(cond)?;
        let c1 = self.to_bool_i1(cc);
        let _ = self.builder.build_conditional_branch(c1, then_bb, else_bb);
        self.builder.position_at_end(then_bb);
        self.gen_block_tail(result, then)?;
        {
            let cur = self.builder.get_insert_block().unwrap();
            if cur.get_terminator().is_none() {
                let _ = self.builder.build_unconditional_branch(merge_bb);
            }
        }
        self.builder.position_at_end(else_bb);
        if let Some((c2, b2)) = elifs.first() {
            self.gen_tail_if(result, c2, &b2[..], &elifs[1..], els)?;
        } else {
            self.gen_block_tail(result, els)?;
        }
        {
            let cur = self.builder.get_insert_block().unwrap();
            if cur.get_terminator().is_none() {
                let _ = self.builder.build_unconditional_branch(merge_bb);
            }
        }
        self.builder.position_at_end(merge_bb);
        Ok(())
    }

    fn gen_stmt(&mut self, st: &Stmt) -> Result<(), String> {
        match st {
            Stmt::Let(id, e, _) => {
                let name = interner().lookup(*id);
                // 被提升为主文件全局的 let：不分配本地槽，直接读写 LLVM 全局
                //（函数内裸名回退也指向它，避免顶层与函数各写一份）
                let slot = match self.mod_globals.get(&name) {
                    Some(gv) if !self.vars.contains_key(&name) => gv.as_pointer_value(),
                    _ => self.alloc(self.xval_ty, &name),
                };
                // 递归闭包：先生成变量槽并绑定，再生成 lambda 体，
                // 使 lambda 体能捕获自身（如 let visit = fn(v){ ... visit(u) ... }）。
                // 捕获存的是槽地址，调用发生在 let 完成之后，时序安全。
                // 仅 Lambda 时提前绑定：普通 let x = x + 1 的 RHS 仍应读外层 x（遮蔽语义）
                if matches!(e, Expr::Lambda(..)) {
                    self.vars.insert(name.clone(), slot);
                }
                let src = self.gen_expr(e)?;
                self.copy(slot, src);
                if let Expr::NewArena(_, cname, _, _) = e {
                    self.var_class.insert(name.clone(), cname.clone());
                }
                // let p = P(...)：类名直接调用构造器，同样绑定变量的类归属
                if let Expr::Call(cname, _, _) = e {
                    if self.classes.contains_key(cname.as_str()) {
                        self.var_class.insert(name.clone(), cname.clone());
                    }
                }
                if let Expr::Lambda(..) = e {
                    if let Some(lf) = self.last_lambda.take() {
                        self.lambda_fn.insert(name.clone(), lf);
                    }
                }
                self.vars.insert(name, slot);
            }
            Stmt::Const(id, e, _) => {
                let name = interner().lookup(*id);
                let slot = match self.mod_globals.get(&name) {
                    Some(gv) if !self.vars.contains_key(&name) => gv.as_pointer_value(),
                    _ => self.alloc(self.xval_ty, &name),
                };
                let src = self.gen_expr(e)?;
                self.copy(slot, src);
                self.vars.insert(name, slot);
            }
            Stmt::Print(args, _) => {
                for a in args {
                    let v = self.gen_expr(a)?;
                    self.emit_value(v);
                }
                let nl = self.builder.build_global_string_ptr("\n", "nl").unwrap();
                let _ = self.builder.build_call(self.printf, &[nl.as_pointer_value().into()], "p");
            }
            Stmt::Expr(e, _) => {
                let _ = self.gen_expr(e)?;
            }
            Stmt::If(cond, then, elifs, els, _) => {
                let parent = self.builder.get_insert_block().unwrap();
                let fnv = parent.get_parent().unwrap();
                let mut conds: Vec<&Expr> = vec![cond];
                for (c, _) in elifs { conds.push(c); }
                let mut branches: Vec<&[Stmt]> = vec![then];
                for (_, b) in elifs { branches.push(b); }
                branches.push(els);
                let merge_bb = self.ctx.append_basic_block(fnv, "merge");
                let n = conds.len();
                let mut i = 0;
                while i < n {
                    let then_bb = self.ctx.append_basic_block(fnv, "then");
                    // 最后条件的 false 目标 = else 块（branches[n]）；否则为下一条件块
                    let next_bb = if i + 1 < n {
                        self.ctx.append_basic_block(fnv, "els")
                    } else {
                        self.ctx.append_basic_block(fnv, "else")
                    };
                    let cc = self.gen_expr(conds[i])?;
                    let c1 = self.to_bool_i1(cc);
                    let _ = self.builder.build_conditional_branch(c1, then_bb, next_bb);
                    self.builder.position_at_end(then_bb);
                    for stmt in branches[i] {
                        self.gen_stmt(stmt)?;
                    }
                    {
                        let cur = self.builder.get_insert_block().unwrap();
                        if cur.get_terminator().is_none() {
                            let _ = self.builder.build_unconditional_branch(merge_bb);
                        }
                    }
                    self.builder.position_at_end(next_bb);
                    i += 1;
                }
                // 在最后的 false 目标（else 块）生成 else 分支内容
                for stmt in branches[n] {
                    self.gen_stmt(stmt)?;
                }
                {
                    let cur = self.builder.get_insert_block().unwrap();
                    if cur.get_terminator().is_none() {
                        let _ = self.builder.build_unconditional_branch(merge_bb);
                    }
                }
                self.builder.position_at_end(merge_bb);
            }
            Stmt::While(cond, body, _) => {
                let parent = self.builder.get_insert_block().unwrap();
                let fnv = parent.get_parent().unwrap();
                let head = self.ctx.append_basic_block(fnv, "while_head");
                let body_bb = self.ctx.append_basic_block(fnv, "while_body");
                let end = self.ctx.append_basic_block(fnv, "while_end");
                let _ = self.builder.build_unconditional_branch(head);
                self.builder.position_at_end(head);
                let cc = self.gen_expr(cond)?;
                let c1 = self.to_bool_i1(cc);
                let _ = self.builder.build_conditional_branch(c1, body_bb, end);
                self.builder.position_at_end(body_bb);
                // 记录循环入口异常栈深度，供 break/continue 恢复
                let ldep = self.alloc(self.ctx.i64_type(), "__loop_depth__");
                let ld0 = self.xj_load_depth();
                let _ = self.builder.build_store(ldep, ld0);
                self.loop_stack.push((head, end, ldep));
                for stmt in body {
                    self.gen_stmt(stmt)?;
                }
                self.loop_stack.pop();
                {
                    let cur = self.builder.get_insert_block().unwrap();
                    if cur.get_terminator().is_none() {
                        let _ = self.builder.build_unconditional_branch(head);
                    }
                }
                self.builder.position_at_end(end);
            }
            Stmt::For(id, start, end, body, _) => {
                let name = interner().lookup(*id);
                let slot = self.alloc(self.xval_ty, &name);
                let sv = self.gen_expr(start)?;
                self.copy(slot, sv);
                self.vars.insert(name, slot);
                let parent = self.builder.get_insert_block().unwrap();
                let fnv = parent.get_parent().unwrap();
                // 运行时分派：start 为生成器对象 → 生成器遍历（对标解释器 for x in gen()），
                // start 为字典 → 字典遍历（for k in dict 迭代键；for k, v in dict 迭代键值，
                // end 编码为 Int64(v 变量 id)，与解释器约定一致），否则走原数值区间循环
                let svt = self.tag(sv);
                let dict_v: Option<(String, PointerValue<'ctx>)> = match end {
                    Expr::Int64(vid, _) => {
                        let vn = interner().lookup(*vid as u32);
                        let vs = self.alloc(self.xval_ty, &vn);
                        self.vars.insert(vn.clone(), vs);
                        Some((vn, vs))
                    }
                    _ => None,
                };
                let isd = self.builder.build_int_compare(
                    IntPredicate::EQ, svt, self.ctx.i32_type().const_int(T_DICT as u64, false), "ford").unwrap();
                let isg = self.builder.build_int_compare(
                    IntPredicate::EQ, svt, self.ctx.i32_type().const_int(T_GENERATOR as u64, false), "forg").unwrap();
                let d_head = self.ctx.append_basic_block(fnv, "dict_head");
                let d_body = self.ctx.append_basic_block(fnv, "dict_body");
                let gchk = self.ctx.append_basic_block(fnv, "gchk");
                let g_head = self.ctx.append_basic_block(fnv, "gen_head");
                let g_body = self.ctx.append_basic_block(fnv, "gen_body");
                let head = self.ctx.append_basic_block(fnv, "for_head");
                let body_bb = self.ctx.append_basic_block(fnv, "for_body");
                let end_bb = self.ctx.append_basic_block(fnv, "for_end");
                // 字典迭代计数器：在分派块里初始化一次（放循环头会每轮清零 → 死循环）
                let diter = self.alloc(self.ctx.i64_type(), "__dict_iter__");
                let _ = self.builder.build_store(diter, self.ctx.i64_type().const_int(0, false));
                // 数组遍历下标（同 diter：分派块初始化一次）
                let aidx = self.alloc(self.ctx.i64_type(), "__arr_iter__");
                let _ = self.builder.build_store(aidx, self.ctx.i64_type().const_int(0, false));
                let _ = self.builder.build_conditional_branch(isd, d_head, gchk);
                self.builder.position_at_end(gchk);
                let isa = self.builder.build_int_compare(
                    IntPredicate::EQ, svt, self.ctx.i32_type().const_int(T_ARRAY as u64, false), "fora").unwrap();
                let achk = self.ctx.append_basic_block(fnv, "arr_chk");
                let a_head = self.ctx.append_basic_block(fnv, "arr_head");
                let a_body = self.ctx.append_basic_block(fnv, "arr_body");
                let _ = self.builder.build_conditional_branch(isg, g_head, achk);
                self.builder.position_at_end(achk);
                let _ = self.builder.build_conditional_branch(isa, a_head, head);
                // ===== 生成器遍历路径 =====
                // gslot 保存生成器对象；每次 next 后 gslot 被产出值覆盖，帧指针先行取出
                // 注意：必须先切到 gen_head 再发射 copy，否则指令落在已终结的分派块里
                self.builder.position_at_end(g_head);
                let gslot = self.alloc(self.xval_ty, "__genobj__");
                self.copy(gslot, sv);
                let gframe0 = self.load_p(gslot);
                self.gen_call_next(gslot, gframe0);
                let ghas = self.builder.build_int_compare(
                    IntPredicate::EQ, self.load_i(gslot), self.ctx.i64_type().const_int(0, false), "g_has").unwrap();
                let _ = self.builder.build_conditional_branch(ghas, g_body, end_bb);
                self.builder.position_at_end(g_body);
                self.copy(slot, gslot);
                let ldep = self.alloc(self.ctx.i64_type(), "__loop_depth__");
                let ld0 = self.xj_load_depth();
                let _ = self.builder.build_store(ldep, ld0);
                self.loop_stack.push((g_head, end_bb, ldep));
                for stmt in body {
                    self.gen_stmt(stmt)?;
                }
                self.loop_stack.pop();
                {
                    let cur = self.builder.get_insert_block().unwrap();
                    if cur.get_terminator().is_none() {
                        let _ = self.builder.build_unconditional_branch(g_head);
                    }
                }
                // ===== 数组遍历路径（for x in arr：逐元素拷贝进循环变量槽）=====
                self.builder.position_at_end(a_head);
                let alen = self.load_i(sv);
                let aiv = self.builder.build_load(self.ctx.i64_type(), aidx, "ai").unwrap().into_int_value();
                let acmp = self.builder.build_int_compare(IntPredicate::SLT, aiv, alen, "acmp").unwrap();
                let _ = self.builder.build_conditional_branch(acmp, a_body, end_bb);
                self.builder.position_at_end(a_body);
                let adata = self.load_p(sv);
                let aelp = unsafe { self.builder.build_gep(self.xval_ty, adata, &[aiv], "aep") }.unwrap();
                self.copy(slot, aelp);
                {
                    let ldep3 = self.alloc(self.ctx.i64_type(), "__loop_depth__");
                    let ld03 = self.xj_load_depth();
                    let _ = self.builder.build_store(ldep3, ld03);
                    self.loop_stack.push((a_head, end_bb, ldep3));
                    for stmt in body {
                        self.gen_stmt(stmt)?;
                    }
                    self.loop_stack.pop();
                    let cur = self.builder.get_insert_block().unwrap();
                    if cur.get_terminator().is_none() {
                        let ni = self.builder.build_int_add(aiv, self.ctx.i64_type().const_int(1, false), "ai2").unwrap();
                        let _ = self.builder.build_store(aidx, ni);
                        let _ = self.builder.build_unconditional_branch(a_head);
                    }
                }
                // ===== 数值区间路径（原逻辑）=====
                self.builder.position_at_end(head);
                let ev = self.gen_expr(end)?;
                let lt = self.num_lt(slot, ev);
                let _ = self.builder.build_conditional_branch(lt, body_bb, end_bb);
                self.builder.position_at_end(body_bb);
                // 记录循环入口异常栈深度，供 break/continue 恢复
                let ldep2 = self.alloc(self.ctx.i64_type(), "__loop_depth__");
                let ld02 = self.xj_load_depth();
                let _ = self.builder.build_store(ldep2, ld02);
                self.loop_stack.push((head, end_bb, ldep2));
                for stmt in body {
                    self.gen_stmt(stmt)?;
                }
                self.loop_stack.pop();
                {
                    let cur = self.builder.get_insert_block().unwrap();
                    if cur.get_terminator().is_none() {
                        let iv = self.load_i(slot);
                        let nv = self.builder.build_int_add(iv, self.ctx.i64_type().const_int(1, false), "inc").unwrap();
                        let _ = self.builder.build_store(self.gep(slot, 1), nv);
                        let _ = self.builder.build_unconditional_branch(head);
                    }
                }
                // ===== 字典遍历路径 =====
                // d[16 + i*40] 处为条目 { key: i8*, val: XVal }；k 写入循环变量，v（若双变量）写入第二变量
                self.builder.position_at_end(d_head);
                let dp = self.load_p(sv);
                let i8ty = self.ctx.i8_type();
                let i64ty = self.ctx.i64_type();
                let db2 = self.builder.build_pointer_cast(dp, i64ty.ptr_type(inkwell::AddressSpace::from(0)), "fdc").unwrap();
                let dcnt = self.builder.build_load(i64ty, db2, "fdcnt").unwrap().into_int_value();
                let dinc = self.ctx.append_basic_block(fnv, "dict_inc");
                let dic = self.builder.build_load(i64ty, diter, "fdi").unwrap().into_int_value();
                let dcond = self.builder.build_int_compare(IntPredicate::SLT, dic, dcnt, "fdc2").unwrap();
                let _ = self.builder.build_conditional_branch(dcond, d_body, end_bb);
                self.builder.position_at_end(d_body);
                {
                    let off = self.builder.build_int_add(i64ty.const_int(16, false), self.builder.build_int_mul(dic, i64ty.const_int(40, false), "fdo").unwrap(), "fdo2").unwrap();
                    let entry = unsafe { self.builder.build_gep(i8ty, dp, &[off], "fde") }.unwrap();
                    let kp = self.builder.build_load(i8ty.ptr_type(inkwell::AddressSpace::from(0)), entry, "fdk").unwrap().into_pointer_value();
                    // 循环变量 k = 字符串
                    let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_STR as u64, false));
                    let _ = self.builder.build_store(self.gep(slot, 1), i64ty.const_int(0, false));
                    let _ = self.builder.build_store(self.gep(slot, 3), kp);
                    if let Some((_, vs)) = dict_v {
                        let valp = unsafe { self.builder.build_gep(i8ty, entry, &[i64ty.const_int(8, false)], "fdv") }.unwrap();
                        let vx = self.builder.build_pointer_cast(valp, self.xval_ptr(), "fdvx").unwrap();
                        self.copy(vs, vx);
                    }
                    let ldep3 = self.alloc(self.ctx.i64_type(), "__loop_depth__");
                    let ld03 = self.xj_load_depth();
                    let _ = self.builder.build_store(ldep3, ld03);
                    self.loop_stack.push((d_head, end_bb, ldep3));
                    for stmt in body {
                        self.gen_stmt(stmt)?;
                    }
                    self.loop_stack.pop();
                    let cur2 = self.builder.get_insert_block().unwrap();
                    if cur2.get_terminator().is_none() {
                        let _ = self.builder.build_unconditional_branch(dinc);
                    }
                }
                self.builder.position_at_end(dinc);
                let dic2 = self.builder.build_load(i64ty, diter, "fdi2").unwrap().into_int_value();
                let dn = self.builder.build_int_add(dic2, i64ty.const_int(1, false), "fdn").unwrap();
                let _ = self.builder.build_store(diter, dn);
                let _ = self.builder.build_unconditional_branch(d_head);
                self.builder.position_at_end(end_bb);
            }
            Stmt::Return(e, _) => {
                // return 提前退出函数：异常栈深度恢复到函数入口值（防止内层 try 未弹栈污染全局计数）
                if let Some(dep) = self.vars.get("__fn_depth__").cloned() {
                    let d0 = self.builder.build_load(self.ctx.i64_type(), dep, "xj_fn_depth").unwrap().into_int_value();
                    self.xj_store_depth(d0);
                }
                let res = self.alloc(self.xval_ty, "ret");
                if let Some(ex) = e {
                    let sv = self.gen_expr(ex)?;
                    self.copy(res, sv);
                } else {
                    self.set_int(res, 0);
                }
                let _ = self.builder.build_return(Some(&res));
            }
            Stmt::Break(_) => {
                if let Some((_, end, ldep)) = self.loop_stack.last().cloned() {
                    // break 跳出 try 体时异常栈要回退到循环入口的深度
                    let ld = self.builder.build_load(self.ctx.i64_type(), ldep, "xj_loop_depth").unwrap().into_int_value();
                    self.xj_store_depth(ld);
                    let _ = self.builder.build_unconditional_branch(end);
                }
            }
            Stmt::Continue(_) => {
                if let Some((head, _, ldep)) = self.loop_stack.last().cloned() {
                    let ld = self.builder.build_load(self.ctx.i64_type(), ldep, "xj_loop_depth").unwrap().into_int_value();
                    self.xj_store_depth(ld);
                    let _ = self.builder.build_unconditional_branch(head);
                }
            }
            Stmt::Yield(e, _) => {
                let res = self.alloc(self.xval_ty, "ret");
                let sv = self.gen_expr(e)?;
                self.copy(res, sv);
                let _ = self.builder.build_return(Some(&res));
            }
            Stmt::Throw(e, _) => {
                let parent = self.builder.get_insert_block().unwrap();
                let fnv = parent.get_parent().unwrap();
                let v = self.gen_expr(e)?;
                let d = self.xj_load_depth();
                // 深度为 0：无 try 捕获，未捕获异常（保持既有行为：打印 + exit）
                let is_zero = self.builder.build_int_compare(
                    IntPredicate::EQ, d, self.ctx.i64_type().const_int(0, false), "xj_none").unwrap();
                let exit_bb = self.ctx.append_basic_block(fnv, "throw_uncaught");
                let unwind_bb = self.ctx.append_basic_block(fnv, "throw_unwind");
                let cont_bb = self.ctx.append_basic_block(fnv, "throw_cont");
                let _ = self.builder.build_conditional_branch(is_zero, exit_bb, unwind_bb);
                self.builder.position_at_end(exit_bb);
                let msg = self.builder.build_global_string_ptr("Error: ", "err").unwrap();
                let _ = self.builder.build_call(self.printf, &[msg.as_pointer_value().into()], "pe");
                self.emit_value(v);
                let _ = self.builder.build_call(self.exit, &[self.ctx.i32_type().const_int(1, false).into()], "ex");
                let _ = self.builder.build_unreachable();
                // 有 try 捕获：值存入当前层槽位，深度回退一层，longjmp 到该层的 setjmp 点
                self.builder.position_at_end(unwind_bb);
                let dm1 = self.builder.build_int_sub(
                    d, self.ctx.i64_type().const_int(1, false), "xj_dm1").unwrap();
                let valp = self.xj_val_ptr(dm1);
                self.copy(valp, v);
                self.xj_store_depth(dm1);
                let bufp = self.xj_buf_ptr(dm1);
                let _ = self.builder.build_call(self.longjmp, &[
                    bufp.into(), self.ctx.i32_type().const_int(1, false).into()], "xj_lj");
                let _ = self.builder.build_unreachable();
                // throw 之后语句不可达：落在独立延续块，避免污染 noreturn 调用所在块
                self.builder.position_at_end(cont_bb);
            }
            Stmt::Try { body, catch_var, handler, .. } => {
                let parent = self.builder.get_insert_block().unwrap();
                let fnv = parent.get_parent().unwrap();
                let body_bb = self.ctx.append_basic_block(fnv, "try_body");
                let catch_bb = self.ctx.append_basic_block(fnv, "try_catch");
                let merge_bb = self.ctx.append_basic_block(fnv, "try_merge");
                // _setjmp(bufs[d], frame_address) —— 首次返回 0 走 body，longjmp 后非 0 走 catch
                let d = self.xj_load_depth();
                let bufp = self.xj_buf_ptr(d);
                let fa = self.builder.build_call(self.frameaddr, &[
                    self.ctx.i32_type().const_int(0, false).into()], "xj_fa").unwrap()
                    .try_as_basic_value().basic().unwrap().into_pointer_value();
                let r = self.builder.build_call(self.setjmp, &[bufp.into(), fa.into()], "xj_sj").unwrap();
                let rv = r.try_as_basic_value().basic().unwrap().into_int_value();
                let not_caught = self.builder.build_int_compare(
                    IntPredicate::EQ, rv, self.ctx.i32_type().const_int(0, false), "xj_first").unwrap();
                let _ = self.builder.build_conditional_branch(not_caught, body_bb, catch_bb);
                // body：压栈（深度 +1），正常走完弹栈回 d
                self.builder.position_at_end(body_bb);
                let dp1 = self.builder.build_int_add(
                    d, self.ctx.i64_type().const_int(1, false), "xj_dp1").unwrap();
                self.xj_store_depth(dp1);
                for s in body { self.gen_stmt(s)?; }
                {
                    let cur = self.builder.get_insert_block().unwrap();
                    if cur.get_terminator().is_none() {
                        self.xj_store_depth(d);
                        let _ = self.builder.build_unconditional_branch(merge_bb);
                    }
                }
                // catch：throw 时把值存在 xj_vals[d]（try 压栈后 depth=d+1，throw 存 depth-1=d）；
                // longjmp 已把深度回退到 d；从槽位取异常值绑定 catch 变量，执行 handler
                self.builder.position_at_end(catch_bb);
                if let Some(cvar) = catch_var {
                    let slot = self.alloc(self.xval_ty, cvar);
                    let valp = self.xj_val_ptr(d);
                    self.copy(slot, valp);
                    self.vars.insert(cvar.clone(), slot);
                }
                for s in handler { self.gen_stmt(s)?; }
                {
                    let cur = self.builder.get_insert_block().unwrap();
                    if cur.get_terminator().is_none() {
                        // handler 走完：恢复深度到 d（相当于 try 已出栈）
                        self.xj_store_depth(d);
                        let _ = self.builder.build_unconditional_branch(merge_bb);
                    }
                }
                self.builder.position_at_end(merge_bb);
            }
            Stmt::UnsafeBlock(body, _) => {
                for s in body { self.gen_stmt(s)?; }
            }
            Stmt::Scope(body, _) => {
                for s in body { self.gen_stmt(s)?; }
            }
            Stmt::TideBlock(body, _) => {
                if tide_codegen_static() {
                    // 静态潮汐：涨潮（记水位入全局栈）→ 块体 → 落潮（top 一条 store 回退）
                    let _ = self.builder.build_call(self.wl_rise, &[], "wlr");
                    for s in body { self.gen_stmt(s)?; }
                    let _ = self.builder.build_call(self.wl_fall, &[], "wlf");
                } else {
                    for s in body { self.gen_stmt(s)?; }
                }
            }
            Stmt::Ebb(_) => {
                // 手动落潮：codegen 侧 no-op
            }
            Stmt::FnDef(_, _, _, _, _, _) => { }
            Stmt::ImportItem { .. } => { }
            _ => {
                return Err(format!("LLVM 后端暂不支持该语句: {:?}", st));
            }
        }
        Ok(())
    }

    fn num_lt(&self, a: PointerValue<'ctx>, b: PointerValue<'ctx>) -> IntValue<'ctx> {
        let af = self.to_f64(a);
        let bf = self.to_f64(b);
        self.builder.build_float_compare(FloatPredicate::OLT, af, bf, "lt").unwrap()
    }
    fn add(&self, a: PointerValue<'ctx>, b: PointerValue<'ctx>) -> PointerValue<'ctx> {
        let af = self.to_f64(a);
        let bf = self.to_f64(b);
        let res = self.alloc(self.xval_ty, "add");
        let sum = self.builder.build_float_add(af, bf, "sum").unwrap();
        let _ = self.builder.build_store(self.gep(res,0), self.ctx.i32_type().const_int(T_FLOAT as u64, false));
        let _ = self.builder.build_store(self.gep(res,2), sum);
        res
    }

    fn gen_expr(&mut self, e: &Expr) -> Result<PointerValue<'ctx>, String> {
        let slot = self.alloc(self.xval_ty, "tmp");
        self.fill_expr(slot, e)?;
        Ok(slot)
    }

    fn gen_template(&mut self, slot: PointerValue<'ctx>, s: &str) -> Result<(), String> {
        enum TmplSeg { Text(String), Interp { expr: String, fmt: Option<String> } }
        let mut segs: Vec<TmplSeg> = Vec::new();
        let mut text = String::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '$' {
                if chars.peek() == Some(&'$') { chars.next(); text.push('$'); }
                else if chars.peek() == Some(&'{') {
                    chars.next();
                    let mut es = String::new();
                    let mut depth = 0i32;
                    loop {
                        match chars.next() {
                            Some('{') => { depth += 1; es.push('{'); }
                            Some('}') => { if depth == 0 { break; } depth -= 1; es.push('}'); }
                            Some(ch) => es.push(ch),
                            None => break,
                        }
                    }
                    if !text.is_empty() { segs.push(TmplSeg::Text(std::mem::take(&mut text))); }
                    let mut top = None; let mut pd = 0i32;
                    for (idx, ch) in es.chars().enumerate() {
                        match ch { '('|'['|'{' => pd+=1, ')'|']'|'}' => pd-=1, ',' if pd==0 => { top=Some(idx); break; }, _ => {} }
                    }
                    if let Some(ci) = top {
                        let val = es[..ci].to_string();
                        let fmt = es[ci+1..].trim().to_string();
                        segs.push(TmplSeg::Interp{ expr: val, fmt: Some(fmt) });
                    } else {
                        segs.push(TmplSeg::Interp{ expr: es, fmt: None });
                    }
                } else {
                    text.push('$');
                }
            } else { text.push(c); }
        }
        if !text.is_empty() { segs.push(TmplSeg::Text(text)); }

        if !segs.iter().any(|x| matches!(x, TmplSeg::Interp{..})) { self.set_str(slot, s); return Ok(()); }

        let i64t = self.ctx.i64_type();
        let i32t = self.ctx.i32_type();
        let cap = i64t.const_int(4096, false);
        let buf = self.builder.build_call(self.malloc, &[cap.into()], "tb").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let mut off = i64t.const_int(0, false);
        // 模板拼接结束块：Interp 分支里创建，段循环结束后统一收口（此前 teseg 无 terminator，
        // termfix 给它补 br block[1] 曾导致模板插值死循环挂起）
        let mut tbe: Option<inkwell::basic_block::BasicBlock> = None;

        for seg in &segs {
            match seg {
                TmplSeg::Text(t) => {
                    let dest = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[off], "td").unwrap() };
                    let size = self.builder.build_int_sub(cap, off, "tsz").unwrap();
                    let f = self.builder.build_global_string_ptr("%s", "tf").unwrap();
                    let st = self.builder.build_global_string_ptr(t, "tst").unwrap();
                    let r = self.builder.build_call(self.snprintf, &[dest.into(), size.into(), f.as_pointer_value().into(), st.as_pointer_value().into()], "tr").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                    let rc = self.builder.build_int_z_extend(r, i64t, "trc").unwrap();
                    off = self.builder.build_int_add(off, rc, "ton").unwrap();
                }
                TmplSeg::Interp{ expr, fmt } => {
                    let mut pp = crate::Parser::new(crate::Tokenizer::new(expr.trim()));
                    let pe = pp.parse_expr();
                    let av = self.gen_expr(&pe)?;
                    // 直接加载 tag 字段（i32）。原 load_i(gep(av,0)) 是双重 gep：
                    // 先取 tag 字段指针又当 xval 基址再偏移，读到的是槽位后的垃圾内存
                    let at = self.builder.build_load(self.ctx.i32_type(), self.gep(av, 0), "at").unwrap().into_int_value();
                    let dest = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[off], "id").unwrap() };
                    let size = self.builder.build_int_sub(cap, off, "isz").unwrap();
                    if let Some(fmtsrc) = fmt {
                        let inner = fmtsrc.trim();
                        let nsrc = inner.strip_prefix('(').and_then(|x| x.strip_suffix(".f")).unwrap_or("").trim().to_string();
                        let mut np = crate::Parser::new(crate::Tokenizer::new(&nsrc));
                        let ne = np.parse_expr();
                        let nv = self.gen_expr(&ne)?;
                        let n = self.load_i(nv);
                        let fv = self.load_f(av);
                        let ff = self.builder.build_global_string_ptr("%.*f", "iff").unwrap();
                        let ni = self.builder.build_int_truncate(n, i32t, "ifn").unwrap();
                        let r = self.builder.build_call(self.snprintf, &[dest.into(), size.into(), ff.as_pointer_value().into(), ni.into(), fv.into()], "ifr").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                        let rc = self.builder.build_int_z_extend(r, i64t, "ifrc").unwrap();
                        off = self.builder.build_int_add(off, rc, "ifon").unwrap();
                    } else {
                        let cur = self.builder.get_insert_block().unwrap();
                        let f = cur.get_parent().unwrap();
                        let bf = self.ctx.append_basic_block(f, "tfseg");
                        let bi = self.ctx.append_basic_block(f, "tiseg");
                        let bb = self.ctx.append_basic_block(f, "tbseg");
                        let bs = self.ctx.append_basic_block(f, "tsseg");
                        let be = self.ctx.append_basic_block(f, "teseg");
                        let m = self.ctx.append_basic_block(f, "tmseg");
                        tbe = Some(be);
                        let is_f = self.builder.build_int_compare(IntPredicate::EQ, at, i32t.const_int(T_FLOAT as u64, false), "sif").unwrap();
                        let is_i = self.builder.build_or(
                            self.builder.build_int_compare(IntPredicate::EQ, at, i32t.const_int(T_INT as u64, false), "sii").unwrap(),
                            self.builder.build_int_compare(IntPredicate::EQ, at, i32t.const_int(T_INT64 as u64, false), "sii64").unwrap(),
                            "siior").unwrap();
                        let is_b = self.builder.build_int_compare(IntPredicate::EQ, at, i32t.const_int(T_BOOL as u64, false), "sib").unwrap();
                        let is_s = self.builder.build_int_compare(IntPredicate::EQ, at, i32t.const_int(T_STR as u64, false), "sis").unwrap();
                        // 链式分派：cur→bi_chk→bb_chk→bs_chk（各块恰好一个 terminator）
                        let bi_chk = self.ctx.append_basic_block(f, "tichk");
                        let bb_chk = self.ctx.append_basic_block(f, "tbchk");
                        let bs_chk = self.ctx.append_basic_block(f, "tschk");
                        let _ = self.builder.build_conditional_branch(is_f, bf, bi_chk);
                        self.builder.position_at_end(bf);
                        let fv = self.load_f(av);
                        let ff = self.builder.build_global_string_ptr("%s", "ffs").unwrap();
                        let sf = self.builder.build_call(self.xdtoa, &[fv.into()], "sfx").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                        let _ = self.builder.build_call(self.snprintf, &[dest.into(), size.into(), ff.as_pointer_value().into(), sf.into()], "sf2");
                        let _ = self.builder.build_unconditional_branch(m);
                        // int 检查块
                        self.builder.position_at_end(bi_chk);
                        let _ = self.builder.build_conditional_branch(is_i, bi, bb_chk);
                        self.builder.position_at_end(bi);
                        let iv = self.load_i(av);
                        let fi = self.builder.build_global_string_ptr("%lld", "fig").unwrap();
                        let _ = self.builder.build_call(self.snprintf, &[dest.into(), size.into(), fi.as_pointer_value().into(), iv.into()], "si2");
                        let _ = self.builder.build_unconditional_branch(m);
                        // bool 检查块
                        self.builder.position_at_end(bb_chk);
                        let _ = self.builder.build_conditional_branch(is_b, bb, bs_chk);
                        self.builder.position_at_end(bb);
                        let ivb = self.load_i(av);
                        let is_true = self.builder.build_int_compare(IntPredicate::NE, ivb, i64t.const_int(0, false), "bt").unwrap();
                        let ts = self.builder.build_global_string_ptr("true", "bt1").unwrap();
                        let fs = self.builder.build_global_string_ptr("false", "bf1").unwrap();
                        let sp = self.builder.build_select(is_true, ts.as_pointer_value(), fs.as_pointer_value(), "bsp").unwrap().into_pointer_value();
                        let _ = self.builder.build_call(self.snprintf, &[dest.into(), size.into(), ff.as_pointer_value().into(), sp.into()], "sb2");
                        let _ = self.builder.build_unconditional_branch(m);
                        // string 检查块（tschk：is_s → bs，否则落 else 块）
                        self.builder.position_at_end(bs_chk);
                        let telse = self.ctx.append_basic_block(f, "txchk");
                        let _ = self.builder.build_conditional_branch(is_s, bs, telse);
                        self.builder.position_at_end(bs);
                        let sps = self.load_p(av);
                        let _ = self.builder.build_call(self.snprintf, &[dest.into(), size.into(), ff.as_pointer_value().into(), sps.into()], "ss2");
                        let _ = self.builder.build_unconditional_branch(m);
                        // else 块
                        self.builder.position_at_end(telse);
                        let ex = self.builder.build_global_string_ptr("(x)", "sex").unwrap();
                        let _ = self.builder.build_call(self.snprintf, &[dest.into(), size.into(), ff.as_pointer_value().into(), ex.as_pointer_value().into()], "se2");
                        let _ = self.builder.build_unconditional_branch(m);
                        // merge：strlen(dest) 作为本段长度
                        self.builder.position_at_end(m);
                        let len = self.builder.build_call(self.strlen, &[dest.into()], "sl").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                        off = self.builder.build_int_add(off, len, "son").unwrap();
                    }
                }
            }
        }
        // 所有段拼接完成：显式终结模板流程（收口到 tbe，避免无 terminator 块被 termfix
        // 补 br block[1] 导致模板插值死循环挂起）
        if let Some(be) = tbe {
            let _ = self.builder.build_unconditional_branch(be);
            self.builder.position_at_end(be);
        }
        self.set_str_ptr(slot, buf);
        Ok(())
    }

    fn fill_expr(&mut self, slot: PointerValue<'ctx>, e: &Expr) -> Result<(), String> {
        match e {
            Expr::Number(n, _) => self.set_int(slot, *n as i64),
            Expr::Int64(n, _) => { self.set_int(slot, *n); let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_INT64 as u64, false)); }
            Expr::Float(f, _) => self.set_float(slot, *f),
            Expr::RawString(s, _) => self.set_str(slot, s),
            Expr::String(s, _) => {
                if s.contains('$') { self.gen_template(slot, s)?; }
                else { self.set_str(slot, s); }
            }
            Expr::Bool(b, _) => self.set_bool(slot, *b),
            Expr::Null(_) => self.set_null(slot),
            Expr::Cast(inner, ty, _) => {
                let v = self.gen_expr(inner)?;
                let fv = self.to_f64(v);
                match ty.as_str() {
                    "i32" | "int" | "i64" => {
                        // 对标解释器 cast_value：整数源按 i64 直转（->i32 截断回绕，
                        // 如 9223372036854775807 -> i32 = -1）；仅浮点源走 fptosi。
                        // 走 f64 中转会丢精度（>2^53 的 i64 变 0）。
                        let at = self.tag(v);
                        let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                        let i_bb = self.ctx.append_basic_block(parent, "cti");
                        let f_bb = self.ctx.append_basic_block(parent, "ctf");
                        let merge = self.ctx.append_basic_block(parent, "ctm");
                        let is_int_src = self.builder.build_or(
                            self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_INT as u64, false), "cis").unwrap(),
                            self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_INT64 as u64, false), "cis64").unwrap(),
                            "cisor").unwrap();
                        let _ = self.builder.build_conditional_branch(is_int_src, i_bb, f_bb);
                        self.builder.position_at_end(i_bb);
                        let raw = self.load_i(v);
                        let iv_int = if ty.as_str() == "i32" || ty.as_str() == "int" {
                            let t32 = self.builder.build_int_truncate(raw, self.ctx.i32_type(), "ctt32").unwrap();
                            self.builder.build_int_s_extend(t32, self.ctx.i64_type(), "ctt32s").unwrap()
                        } else { raw };
                        let _ = self.builder.build_unconditional_branch(merge);
                        self.builder.position_at_end(f_bb);
                        let f = self.load_f(v);
                        let iv_flt = if ty.as_str() == "i32" || ty.as_str() == "int" {
                            let i32v = self.builder.build_float_to_signed_int(f, self.ctx.i32_type(), "cti32").unwrap();
                            self.builder.build_int_s_extend(i32v, self.ctx.i64_type(), "cti32s").unwrap()
                        } else {
                            self.builder.build_float_to_signed_int(f, self.ctx.i64_type(), "cti").unwrap()
                        };
                        let _ = self.builder.build_unconditional_branch(merge);
                        self.builder.position_at_end(merge);
                        let iv = self.builder.build_phi(self.ctx.i64_type(), "ctiv").unwrap();
                        iv.add_incoming(&[(&iv_int, i_bb), (&iv_flt, f_bb)]);
                        if ty.as_str() == "i64" {
                            self.set_int64(slot, iv.as_basic_value().into_int_value());
                        } else {
                            self.set_int(slot, 0);
                            let _ = self.builder.build_store(self.gep(slot, 1), iv.as_basic_value().into_int_value());
                        }
                    }
                    "float" | "f64" | "double" => {
                        self.set_float(slot, 0.0);
                        let _ = self.builder.build_store(self.gep(slot, 2), fv);
                    }
                    "bool" => {
                        let b = self.to_bool_i1(v);
                        self.set_bool(slot, false);
                        let _ = self.builder.build_store(self.gep(slot, 1), self.builder.build_int_z_extend(b, self.ctx.i64_type(), "cb").unwrap());
                    }
                    "str" | "string" => {
                        // 复用 to_str 内建的 tag 分发（bool/float/int/str 已实现）
                        let call = Expr::Call("to_str".to_string(), vec![(**inner).clone()], 0);
                        self.fill_expr(slot, &call)?;
                    }
                    _ => return Err(format!("LLVM 后端暂不支持 cast 到 {}", ty)),
                }
            }
            Expr::Ident(id, _) => {
                let name = interner().lookup(*id);
                // null 字面量（对标解释器 7308：Ident("null") 返回 Value::Null）
                if name == "null" {
                    self.set_null(slot);
                    return Ok(());
                }
                if name.contains("::") {
                    if let Some(ce) = self.mod_consts.get(&name).cloned() {
                        let v = self.gen_expr(&ce)?;
                        self.copy(slot, v);
                        return Ok(());
                    }
                    if let Some(gv) = self.mod_globals.get(&name) {
                        self.copy(slot, gv.as_pointer_value());
                        return Ok(());
                    }
                }
                let vp = match self.vars.get(&name).cloned() {
                    Some(v) => v,
                    // 主文件提升全局：函数内裸名读取回退（vars 优先，支持局部遮蔽）
                    None => match self.mod_globals.get(&name) {
                        Some(gv) => gv.as_pointer_value(),
                        // 具名函数作为值：包装成 0 捕获闭包对象（对标解释器函数即值）
                        None if self.fns.contains_key(name.as_str()) => {
                            self.make_fn_closure(slot, &name);
                            return Ok(());
                        }
                        None => return Err(format!("变量未定义: {}", name)),
                    },
                };
                self.copy(slot, vp);
            }
            Expr::Neg(e, _) => {
                let v = self.gen_expr(e)?;
                let nv = self.neg(v);
                self.copy(slot, nv);
            }
            Expr::Not(e, _) => {
                let v = self.gen_expr(e)?;
                let b = self.truthy_i1(v);
                let nb = self.builder.build_xor(b, self.ctx.bool_type().const_int(1, false), "not").unwrap();
                self.set_bool_rt(slot, nb);
            }
            Expr::BitNot(e, _) => {
                let v = self.gen_expr(e)?;
                let iv = self.load_i(v);
                let nb = self.builder.build_xor(iv, self.ctx.i64_type().const_int(!0i64 as u64, true), "bnot").unwrap();
                self.store_int_result(slot, nb, self.builder.build_int_compare(IntPredicate::EQ, self.tag(v), self.ctx.i32_type().const_int(T_INT64 as u64, false), "bn64").unwrap());
            }
            Expr::NewArena(_arena, cname, args, _) => {
                let ci = self.classes.get(cname).cloned().ok_or_else(|| format!("未知类 {}", cname))?;
                let n = ci.fields.len() as u64;
                let sz = self.xval_ty.size_of().unwrap().get_zero_extended_constant().unwrap_or(32);
                let bytes = n * sz;
                let arr = self.builder.build_call(self.malloc, &[self.ctx.i64_type().const_int(bytes, false).into()], "arr").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                for i in 0..ci.fields.len() {
                    let el = unsafe { self.builder.build_gep(self.xval_ty, arr, &[self.ctx.i64_type().const_int(i as u64, false)], "fld") }.unwrap();
                    self.set_int(el, 0);
                }
                self.set_int(slot, T_INSTANCE);
                let _ = self.builder.build_store(self.gep(slot, 1), self.ctx.i64_type().const_int(n, false));
                let _ = self.builder.build_store(self.gep(slot, 3), arr);
                if let Some(ctor_f) = &ci.ctor {
                    let sym = format!("cls__{}__{}", cname.replace("::", "__"), ctor_f.name);
                    if let Some(fv) = self.fns.get(&sym).cloned() {
                        let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = vec![slot.into()];
                        for a in args {
                            let av = self.gen_expr(a)?;
                            cargs.push(av.into());
                        }
                        let _ = self.builder.build_call(fv, &cargs, "ctr");
                    } else { return Err(format!("类 {} 缺构造器 new", cname)); }
                } else if !args.is_empty() {
                    return Err(format!("类 {} 无构造器但传了参数", cname));
                }
            }
            Expr::Member(obj, fname_id, _) => {
                let fname = interner().lookup(*fname_id);
                // 类实例字段（原路径）；非类实例回退对标解释器：.f 标量转浮点、.len 取字符串/数组长度
                match self.expr_class(obj) {
                    Ok(cname) => {
                        let ci = self.classes.get(&cname).cloned().ok_or_else(|| format!("未知类 {}", cname))?;
                        let idx = self.field_index(&cname, &fname).ok_or_else(|| format!("类 {} 无字段 {}", cname, fname))?;
                        let objv = self.gen_expr(obj)?;
                        let arr = self.load_p(objv);
                        let el = unsafe { self.builder.build_gep(self.xval_ty, arr, &[self.ctx.i64_type().const_int(idx, false)], "m") }.unwrap();
                        self.copy(slot, el);
                    }
                    Err(e) => {
                        if fname == "f" {
                            let ov = self.gen_expr(obj)?;
                            let fv = self.to_f64(ov);
                            let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_FLOAT as u64, false));
                            let _ = self.builder.build_store(self.gep(slot, 2), fv);
                        } else if fname == "len" {
                            let ov = self.gen_expr(obj)?;
                            let otag = self.tag(ov);
                            let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                            let s_bb = self.ctx.append_basic_block(parent, "mlen_s");
                            let a_bb = self.ctx.append_basic_block(parent, "mlen_a");
                            let m = self.ctx.append_basic_block(parent, "mlen_m");
                            let is_s = self.builder.build_int_compare(IntPredicate::EQ, otag, self.ctx.i32_type().const_int(T_STR as u64, false), "mls").unwrap();
                            let _ = self.builder.build_conditional_branch(is_s, s_bb, a_bb);
                            self.builder.position_at_end(s_bb);
                            let sp = self.load_p(ov);
                            let sl = self.builder.build_call(self.strlen, &[sp.into()], "mll").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                            let _ = self.builder.build_unconditional_branch(m);
                            self.builder.position_at_end(a_bb);
                            let al = self.builder.build_load(self.ctx.i64_type(), self.gep(ov, 1), "mla").unwrap().into_int_value();
                            let _ = self.builder.build_unconditional_branch(m);
                            self.builder.position_at_end(m);
                            let lv = self.builder.build_phi(self.ctx.i64_type(), "mllen").unwrap();
                            lv.add_incoming(&[(&sl as &dyn inkwell::values::BasicValue, s_bb), (&al as &dyn inkwell::values::BasicValue, a_bb)]);
                            let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_INT as u64, false));
                            let _ = self.builder.build_store(self.gep(slot, 1), lv.as_basic_value());
                        } else {
                            return Err(e);
                        }
                    }
                }
            }
            Expr::MemberAssign(obj, fname_id, val, _) => {
                let cname = self.expr_class(obj)?;
                let ci = self.classes.get(&cname).cloned().ok_or_else(|| format!("未知类 {}", cname))?;
                let fname = interner().lookup(*fname_id);
                let idx = ci.fields.iter().position(|f| f == &fname).ok_or_else(|| format!("类 {} 无字段 {}", cname, fname))? as u64;
                let objv = self.gen_expr(obj)?;
                let arr = self.load_p(objv);
                let el = unsafe { self.builder.build_gep(self.xval_ty, arr, &[self.ctx.i64_type().const_int(idx, false)], "m") }.unwrap();
                let v = self.gen_expr(val)?;
                self.copy(el, v);
                self.copy(slot, el);
            }
            Expr::MethodCall(obj, mname_id, args, _) => {
                let mname = interner().lookup(*mname_id);
                // 模块点号调用兼容：os.getcwd(...) / lib.os.chdir(...) → os::getcwd（对标解释器 7841）
                if let Expr::Ident(mid, _) = &**obj {
                    let full = format!("{}::{}", interner().lookup(*mid), mname);
                    if full.starts_with("os::") || full.starts_with("dl_") || full.starts_with("net_") {
                        self.gen_lib_func(slot, &full, args)?;
                        return Ok(());
                    }
                }
                if matches!(mname.as_str(), "map" | "filter" | "reduce" | "join" | "sort") {
                    let mut all_args: Vec<Expr> = vec![(**obj).clone()];
                    all_args.extend(args.iter().cloned());
                    let call_expr = Expr::Call(mname.to_string(), all_args, 0);
                    self.fill_expr(slot, &call_expr)?;
                    return Ok(());
                }
                // 生成器 next()：运行时按对象标签分派（对标 generator_next_val，done 返回哨兵 0）
                if mname == "next" && args.is_empty() {
                    let ov = self.gen_expr(obj)?;
                    let otag = self.tag(ov);
                    let isg = self.builder.build_int_compare(
                        IntPredicate::EQ, otag, self.ctx.i32_type().const_int(T_GENERATOR as u64, false), "isgen").unwrap();
                    let parent = self.builder.get_insert_block().unwrap();
                    let fnv = parent.get_parent().unwrap();
                    let gbb = self.ctx.append_basic_block(fnv, "gnext_g");
                    let nbb = self.ctx.append_basic_block(fnv, "gnext_n");
                    let mb = self.ctx.append_basic_block(fnv, "gnext_m");
                    let _ = self.builder.build_conditional_branch(isg, gbb, nbb);
                    self.builder.position_at_end(gbb);
                    let frame = self.load_p(ov);
                    self.gen_call_next(slot, frame);
                    let _ = self.builder.build_unconditional_branch(mb);
                    self.builder.position_at_end(nbb);
                    // 非生成器对象：打印错误并退出（解释器会 panic）
                    let msg = self.builder.build_global_string_ptr("Error: next() 仅支持生成器对象\n", "gnerr").unwrap();
                    let _ = self.builder.build_call(self.printf, &[msg.as_pointer_value().into()], "gne");
                    let _ = self.builder.build_call(self.exit, &[self.ctx.i32_type().const_int(1, false).into()], "gnex");
                    let _ = self.builder.build_unreachable();
                    self.builder.position_at_end(mb);
                    return Ok(());
                }
                let cname = self.expr_class(obj)?;
                let mname = interner().lookup(*mname_id);
                let sym = self.method_sym(&cname, &mname).ok_or_else(|| format!("类 {} 无方法 {}", cname, mname))?;
                let fv = self.fns.get(&sym).cloned().ok_or_else(|| format!("函数不存在: {}", sym))?;
                let objv = self.gen_expr(obj)?;
                let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = vec![objv.into()];
                for a in args {
                    let av = self.gen_expr(a)?;
                    cargs.push(av.into());
                }
                let rv = self.builder.build_call(fv, &cargs, "mc").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                self.copy(slot, rv);
            }
            Expr::BinOp(a, op, b, _) => {
                self.gen_binop(slot, a, op.clone(), b)?;
            }
            Expr::Assign(id, val, _) => {
                let name = interner().lookup(*id);
                let target = self.vars.get(&name).cloned()
                    .or_else(|| self.mod_globals.get(&name).map(|gv| gv.as_pointer_value()))
                    .ok_or_else(|| format!("变量未定义: {}", name))?;
                let src = self.gen_expr(val)?;
                self.copy(target, src);
                self.copy(slot, target);
            }
            Expr::Call(name, args, _) => {
                // super(...)：在子类构造器内调用父类构造（对标解释器 7806：
                // 取 current_class 的父类 ctor，绑定当前 self 调用）
                if name == "super" {
                    let cc = self.cur_class.clone().ok_or_else(|| "super 只能在类方法内使用".to_string())?;
                    let ci = self.classes.get(&cc).cloned().ok_or_else(|| format!("未知类 {}", cc))?;
                    let pn = ci.superclass.clone().ok_or_else(|| format!("类 {} 没有父类，不能调用 super", cc))?;
                    let pci = self.classes.get(&pn).cloned().ok_or_else(|| format!("父类 {} 不存在", pn))?;
                    let ctor = pci.ctor.ok_or_else(|| format!("父类 {} 没有构造函数", pn))?;
                    let sym = format!("cls__{}__{}", pn.replace("::", "__"), ctor.name);
                    let fv = self.fns.get(&sym).cloned().ok_or_else(|| format!("函数不存在: {}", sym))?;
                    let selfp = self.vars.get("self").cloned().ok_or_else(|| "super 必须与 self 实例一起使用".to_string())?;
                    let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = vec![selfp.into()];
                    for a in args {
                        let av = self.gen_expr(a)?;
                        cargs.push(av.into());
                    }
                    let _ = self.builder.build_call(fv, &cargs, "spr");
                    self.set_int(slot, 0);
                    return Ok(());
                }
                // dl_* / os::* 系统内建（对标解释器 lib_funcs）
                if name.starts_with("dl_") || name.starts_with("os::") || name.starts_with("net_") {
                    self.gen_lib_func(slot, name, args)?;
                    return Ok(());
                }
                // win_* GUI 内建（对标解释器 lib_funcs：win_create/win_next/win_flush/win_wbuf）
                if name == "win_create" && args.len() == 3 {
                    return self.gen_win_create(slot, args);
                }
                if name == "win_next" && args.len() == 1 {
                    return self.gen_win_next(slot, args);
                }
                if name == "win_flush" && args.len() == 1 {
                    let hv = self.gen_expr(&args[0])?;
                    let hwnd = self.load_i(hv);
                    let ff = self.ensure_xwin_flush();
                    let _ = self.builder.build_call(ff, &[hwnd.into()], "xwfl");
                    self.set_bool(slot, true);
                    return Ok(());
                }
                if name == "win_wbuf" && args.len() == 1 {
                    let nv = self.gen_expr(&args[0])?;
                    let n = self.load_i(nv);
                    let i64t = self.ctx.i64_type();
                    let toosmall = self.builder.build_int_compare(IntPredicate::SLT, n, i64t.const_int(16, false), "wbts").unwrap();
                    let n2 = self.builder.build_select(toosmall, i64t.const_int(16, false), n, "wbn").unwrap().into_int_value();
                    let bytes = self.builder.build_int_mul(n2, i64t.const_int(2, false), "wbb").unwrap();
                    let p = self.builder.build_call(self.ext("calloc"), &[bytes.into(), i64t.const_int(1, false).into()], "wbp").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let pi = self.builder.build_ptr_to_int(p, i64t, "wbpi").unwrap();
                    self.set_int_value(slot, pi);
                    return Ok(());
                }
                // 类名直接调用：P(args) 等价 new("P", args)，复用 NewArena 的实例化路径
                if self.classes.contains_key(name.as_str()) {
                    let call = Expr::NewArena(Box::new(Expr::Null(0)), name.clone(), args.clone(), 0);
                    self.fill_expr(slot, &call)?;
                    return Ok(());
                }
                // lambda_fn 是全局表、按裸名索引；当前函数 vars 里有同名变量（如递归闭包的捕获参数槽）
                // 时必须走槽内闭包的间接调用，否则会引用其他函数注册的 lambda 及其外层槽 → 跨函数非法引用
                if let Some((fv, capts)) = self.lambda_fn.get(name).cloned().filter(|_| !self.vars.contains_key(name)) {
                    let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = Vec::new();
                    for a in args {
                        let av = self.gen_expr(a)?;
                        cargs.push(av.into());
                    }
                    for (_, cs) in &capts {
                        cargs.push((*cs).into());
                    }
                    let call = self.builder.build_call(fv, &cargs, "lcall").unwrap();
                    let rv = call.try_as_basic_value().unwrap_basic().into_pointer_value();
                    self.copy(slot, rv);
                } else if name == "new" && !args.is_empty() {
                    let cname = match &args[0] {
                        Expr::String(s, _) => s.clone(),
                        Expr::RawString(s, _) => s.clone(),
                        _ => return Err("new 后必须跟类名字符串".to_string()),
                    };
                    let ci = self.classes.get(&cname).cloned().ok_or_else(|| format!("未知类 {}", cname))?;
                    let n = ci.fields.len() as u64;
                    let sz = self.xval_ty.size_of().unwrap().get_zero_extended_constant().unwrap_or(32);
                    let bytes = n * sz;
                    let arr = self.builder.build_call(self.malloc, &[self.ctx.i64_type().const_int(bytes, false).into()], "arr").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    for i in 0..ci.fields.len() {
                        let el = unsafe { self.builder.build_gep(self.xval_ty, arr, &[self.ctx.i64_type().const_int(i as u64, false)], "fld") }.unwrap();
                        self.set_int(el, 0);
                    }
                    self.set_int(slot, T_INSTANCE);
                    let _ = self.builder.build_store(self.gep(slot, 1), self.ctx.i64_type().const_int(n, false));
                    let _ = self.builder.build_store(self.gep(slot, 3), arr);
                    if let Some(ctor_f) = &ci.ctor {
                        let sym = format!("cls__{}__{}", cname.replace("::", "__"), ctor_f.name);
                        if let Some(fv) = self.fns.get(&sym).cloned() {
                            let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = vec![slot.into()];
                            for a in &args[1..] {
                                let av = self.gen_expr(a)?;
                                cargs.push(av.into());
                            }
                            let _ = self.builder.build_call(fv, &cargs, "ctr");
                        } else { return Err(format!("类 {} 缺构造器 new", cname)); }
                    }
                } else if name == "print" {
                    for a in args {
                        let v = self.gen_expr(a)?;
                        self.emit_value(v);
                    }
                    let nl = self.builder.build_global_string_ptr("\n", "nl").unwrap();
                    let _ = self.builder.build_call(self.printf, &[nl.as_pointer_value().into()], "p");
                    self.set_int(slot, 0);
                } else if (name == "printnw" || name == "printnowrap") && args.len() == 1 {
                    // 不换行打印单值（对标解释器 printnw/printnowrap）
                    let v = self.gen_expr(&args[0])?;
                    self.emit_value(v);
                    self.set_int(slot, 0);
                } else if name == "to_float" && args.len() == 1 {
                    self.to_float(slot, &args[0])?;
                } else if name == "to_int" && args.len() == 1 {
                    let iv = self.gen_expr(&args[0])?;
                    let itag = self.tag(iv);
                    let isf = self.builder.build_int_compare(IntPredicate::EQ, itag, self.ctx.i32_type().const_int(T_FLOAT as u64, false), "isf").unwrap();
                    let fparent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let fbb = self.ctx.append_basic_block(fparent, "toif");
                    let ibb = self.ctx.append_basic_block(fparent, "toii");
                    let imerge = self.ctx.append_basic_block(fparent, "toim");
                    let _ = self.builder.build_conditional_branch(isf, fbb, ibb);
                    self.builder.position_at_end(fbb);
                    let fv0 = self.load_f(iv);
                    let ico = self.builder.build_float_to_signed_int(fv0, self.ctx.i64_type(), "fi").unwrap();
                    self.set_int(slot, 0);
                    let _ = self.builder.build_store(self.gep(slot, 1), ico);
                    let _ = self.builder.build_unconditional_branch(imerge);
                    self.builder.position_at_end(ibb);
                    self.set_int(slot, 0);
                    let iiv = self.load_i(iv);
                    let _ = self.builder.build_store(self.gep(slot, 1), iiv);
                    let _ = self.builder.build_unconditional_branch(imerge);
                    self.builder.position_at_end(imerge);

                } else if name == "wh_anchor" && args.len() == 2 {
                    // 水位栈段无页级晋升概念：编译期逃逸安置替代，no-op
                    for a in args { let _ = self.gen_expr(a)?; }
                    self.set_int(slot, 1);
                } else if name == "wh_poison" && args.len() == 2 {
                    // 栈段 bump 无清理表：落潮整段回退，no-op
                    for a in args { let _ = self.gen_expr(a)?; }
                    self.set_int(slot, 1);
                } else if name == "wh_stats" && args.is_empty() {
                    self.set_int(slot, 0);
                } else if name == "tide_mode" && (args.is_empty() || args.len() == 1) {
                    // 潮汐模式：codegen 侧模式编译期固定（2=static / 0=rc 记账层），setter 忽略
                    for a in args { let _ = self.gen_expr(a)?; }
                    let m = if tide_codegen_static() { 2i64 } else { 0 };
                    self.set_int(slot, m);
                } else if name == "wh_alloc" && args.len() == 1 {
                    // 水位栈段 bump 分配：返回裸指针（以 i64 存放）
                    let szv = self.gen_expr(&args[0])?;
                    let szi = self.load_i(szv);
                    let p = self.builder.build_call(self.wl_alloc, &[szi.into()], "wa").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let pv = self.builder.build_ptr_to_int(p, self.ctx.i64_type(), "wapi").unwrap();
                    self.set_ptr(slot, pv);
                } else if name == "wh_read" && args.len() == 2 {
                    let pv = self.gen_expr(&args[0])?;
                    let ov = self.gen_expr(&args[1])?;
                    let pi = self.load_i(pv);
                    let oi = self.load_i(ov);
                    let p = self.builder.build_int_to_ptr(pi, self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), "wrp").unwrap();
                    let q = unsafe { self.builder.build_in_bounds_gep(self.ctx.i8_type(), p, &[oi], "wro") }.unwrap();
                    let v = self.builder.build_load(self.ctx.i64_type(), q, "wrl").unwrap().into_int_value();
                    self.set_i64_rt(slot, v);
                } else if name == "wh_write" && args.len() == 3 {
                    let pv = self.gen_expr(&args[0])?;
                    let ov = self.gen_expr(&args[1])?;
                    let vv = self.gen_expr(&args[2])?;
                    let pi = self.load_i(pv);
                    let oi = self.load_i(ov);
                    let vi = self.load_i(vv);
                    let p = self.builder.build_int_to_ptr(pi, self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), "wwp").unwrap();
                    let q = unsafe { self.builder.build_in_bounds_gep(self.ctx.i8_type(), p, &[oi], "wwo") }.unwrap();
                    let _ = self.builder.build_store(q, vi);
                    self.set_int(slot, 0);
                } else if name == "watermark" && args.is_empty() {
                    // TideFlow 调试 API：codegen 侧无潮帧跟踪，返回 0
                    self.set_int(slot, 0);
                } else if name == "now" && args.is_empty() {
                    let ft = self.builder.build_call(self.malloc, &[self.ctx.i64_type().const_int(8, false).into()], "ft").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let _ = self.builder.build_call(self.gsf, &[ft.into()], "gtd");
                    let lo = unsafe { self.builder.build_gep(self.ctx.i8_type(), ft, &[self.ctx.i64_type().const_int(0, false)], "ftlo") }.unwrap();
                    let hi = unsafe { self.builder.build_gep(self.ctx.i8_type(), ft, &[self.ctx.i64_type().const_int(4, false)], "fthi") }.unwrap();
                    let lov = self.builder.build_load(self.ctx.i32_type(), lo, "lov").unwrap().into_int_value();
                    let hiv = self.builder.build_load(self.ctx.i32_type(), hi, "hiv").unwrap().into_int_value();
                    let lov64 = self.builder.build_int_z_extend(lov, self.ctx.i64_type(), "lov64").unwrap();
                    let hiv64 = self.builder.build_int_z_extend(hiv, self.ctx.i64_type(), "hiv64").unwrap();
                    let him = self.builder.build_left_shift(hiv64, self.ctx.i64_type().const_int(32, false), "him").unwrap();
                    let ft100 = self.builder.build_or(him, lov64, "ft100").unwrap();
                    let us1601 = self.builder.build_int_unsigned_div(ft100, self.ctx.i64_type().const_int(10, false), "us1601").unwrap();
                    let off = self.ctx.i64_type().const_int(11644473600000000u64, false);
                    let us = self.builder.build_int_sub(us1601, off, "us").unwrap();
                    let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_FLOAT as u64, false));
                    let f = self.builder.build_signed_int_to_float(us, self.ctx.f64_type(), "usf").unwrap();
                    let _ = self.builder.build_store(self.gep(slot, 2), f);
                } else if name == "len" && args.len() == 1 {
                    let av = self.gen_expr(&args[0])?;
                    let at = self.tag(av);
                    let is_arr = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_ARRAY as u64, false), "isarr").unwrap();
                    self.set_int(slot, 0);
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    // 字典：报错退出（对标解释器 panic "len() 仅支持字符串和数组"）
                    let is_dict_l = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_DICT as u64, false), "islnd").unwrap();
                    let ld_bb = self.ctx.append_basic_block(parent, "lnd");
                    let a_bb = self.ctx.append_basic_block(parent, "lena");
                    let s_bb = self.ctx.append_basic_block(parent, "lens");
                    let merge = self.ctx.append_basic_block(parent, "lenm");
                    let lchk = self.ctx.append_basic_block(parent, "lenchk");
                    let _ = self.builder.build_conditional_branch(is_dict_l, ld_bb, lchk);
                    self.builder.position_at_end(lchk);
                    let _ = self.builder.build_conditional_branch(is_arr, a_bb, s_bb);
                    self.builder.position_at_end(ld_bb);
                    {
                        let msg = self.builder.build_global_string_ptr("Error: len() 仅支持字符串和数组\n", "lnd2").unwrap();
                        let _ = self.builder.build_call(self.printf, &[msg.as_pointer_value().into()], "lnd3");
                        let _ = self.builder.build_call(self.exit, &[self.ctx.i32_type().const_int(1, false).into()], "lnd4");
                        let _ = self.builder.build_unreachable();
                    }
                    self.builder.position_at_end(a_bb);
                    let il = self.load_i(av);
                    self.set_int(slot, 0);
                    let _ = self.builder.build_store(self.gep(slot, 1), il);
                    let _ = self.builder.build_unconditional_branch(merge);
                    self.builder.position_at_end(s_bb);
                    let p1 = self.load_p(av);
                    let ll = self.builder.build_call(self.strlen, &[p1.into()], "ll").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                    self.set_int(slot, 0);
                    let _ = self.builder.build_store(self.gep(slot, 1), ll);
                    let _ = self.builder.build_unconditional_branch(merge);
                    self.builder.position_at_end(merge);
                } else if name == "index_of" && args.len() == 2 {
                    let sv = self.gen_expr(&args[0])?;
                    let subv = self.gen_expr(&args[1])?;
                    let sp = self.load_p(sv);
                    let subp = self.load_p(subv);
                    let res = self.builder.build_call(self.strstr, &[sp.into(), subp.into()], "find").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let z = self.builder.build_is_null(res, "zn").unwrap();
                    let dif = self.builder.build_ptr_to_int(res, self.ctx.i64_type(), "dif").unwrap();
                    let spi = self.builder.build_ptr_to_int(sp, self.ctx.i64_type(), "spi").unwrap();
                    let off = self.builder.build_int_sub(dif, spi, "off").unwrap();
                    let m1 = self.ctx.i64_type().const_int((-1i64) as u64, false);
                    let sel = self.builder.build_select(z, m1, off, "idx").unwrap().into_int_value();
                    self.set_int(slot, 0);
                    let _ = self.builder.build_store(self.gep(slot, 1), sel);
                } else if name == "abs" && args.len() == 1 {
                    let av = self.gen_expr(&args[0])?;
                    let at = self.tag(av);
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let abf = self.ctx.append_basic_block(parent, "abf");
                    let abi = self.ctx.append_basic_block(parent, "abi");
                    let abm = self.ctx.append_basic_block(parent, "abm");
                    let is_f = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_FLOAT as u64, false), "abf").unwrap();
                    let _ = self.builder.build_conditional_branch(is_f, abf, abi);
                    self.builder.position_at_end(abf);
                    {
                        let fv = self.load_f(av);
                        let fa = self.builder.build_call(self.fabs, &[fv.into()], "afa").unwrap().try_as_basic_value().unwrap_basic().into_float_value();
                        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_FLOAT as u64, false));
                        let _ = self.builder.build_store(self.gep(slot, 2), fa);
                        let _ = self.builder.build_unconditional_branch(abm);
                    }
                    self.builder.position_at_end(abi);
                    {
                        let iv = self.load_i(av);
                        let zero = self.ctx.i64_type().const_int(0, false);
                        let neg = self.builder.build_int_neg(iv, "abn").unwrap();
                        let lt = self.builder.build_int_compare(IntPredicate::SLT, iv, zero, "abl").unwrap();
                        let av2 = self.builder.build_select(lt, neg, iv, "aba").unwrap().into_int_value();
                        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_INT as u64, false));
                        let _ = self.builder.build_store(self.gep(slot, 1), av2);
                        let _ = self.builder.build_unconditional_branch(abm);
                    }
                    self.builder.position_at_end(abm);
                } else if name == "type" && args.len() == 1 {
                    let av = self.gen_expr(&args[0])?;
                    let at = self.tag(av);
                    let names = ["int", "float", "str", "bool", "array", "instance", "dict", "range", "ptr", "func"];
                    let gstrs: Vec<_> = names.iter().map(|s| self.builder.build_global_string_ptr(s, "tys").unwrap().as_pointer_value()).collect();
                    let mut sel = gstrs[0];
                    for (i, g) in gstrs.iter().enumerate() {
                        let isi = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(i as u64, false), "tyc").unwrap();
                        sel = self.builder.build_select(isi, *g, sel, "tys").unwrap().into_pointer_value();
                    }
                    self.set_str_ptr(slot, sel);
                } else if name == "to_str" && args.len() == 1 {
                    let av = self.gen_expr(&args[0])?;
                    let at = self.tag(av);
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let tn_chk = self.ctx.append_basic_block(parent, "tsn");
                    let tn_bb = self.ctx.append_basic_block(parent, "tsnb");
                    let tb_bb = self.ctx.append_basic_block(parent, "tsbb");
                    let tf_chk = self.ctx.append_basic_block(parent, "tsf");
                    let tf_bb = self.ctx.append_basic_block(parent, "tsfb");
                    let ti_chk = self.ctx.append_basic_block(parent, "tsi");
                    let ti_bb = self.ctx.append_basic_block(parent, "tsib");
                    let ts_chk = self.ctx.append_basic_block(parent, "tss");
                    let ts_bb = self.ctx.append_basic_block(parent, "tssb");
                    let to_bb = self.ctx.append_basic_block(parent, "tsob");
                    let tmerge = self.ctx.append_basic_block(parent, "tsm");
                    let is_b = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_BOOL as u64, false), "tb").unwrap();
                    let is_n2 = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_NULL as u64, false), "tn").unwrap();
                    let _ = self.builder.build_conditional_branch(is_b, tb_bb, tn_chk);
                    self.builder.position_at_end(tn_chk);
                    let _ = self.builder.build_conditional_branch(is_n2, tn_bb, tf_chk);
                    self.builder.position_at_end(tn_bb);
                    {
                        self.set_str_ptr(slot, self.builder.build_global_string_ptr("null", "tsn2").unwrap().as_pointer_value());
                        let _ = self.builder.build_unconditional_branch(tmerge);
                    }
                    self.builder.position_at_end(tb_bb);
                    {
                        let iv = self.load_i(av);
                        let is_true = self.builder.build_int_compare(IntPredicate::NE, iv, self.ctx.i64_type().const_int(0, false), "bt").unwrap();
                        let ts = self.builder.build_global_string_ptr("true", "ts").unwrap();
                        let fs = self.builder.build_global_string_ptr("false", "ts").unwrap();
                        let sp = self.builder.build_select(is_true, ts.as_pointer_value(), fs.as_pointer_value(), "bsp").unwrap().into_pointer_value();
                        self.set_str_ptr(slot, sp);
                        let _ = self.builder.build_unconditional_branch(tmerge);
                    }
                    self.builder.position_at_end(tf_chk);
                    let is_f = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_FLOAT as u64, false), "tf").unwrap();
                    let _ = self.builder.build_conditional_branch(is_f, tf_bb, ti_chk);
                    self.builder.position_at_end(tf_bb);
                    {
                        let fv0 = self.load_f(av);
                        let sts = self.builder.build_call(self.xdtoa, &[fv0.into()], "ftos").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                        self.set_str_ptr(slot, sts);
                        let _ = self.builder.build_unconditional_branch(tmerge);
                    }
                    self.builder.position_at_end(ti_chk);
                    let is_i = self.builder.build_or(
                        self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_INT as u64, false), "ti").unwrap(),
                        self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_INT64 as u64, false), "ti64").unwrap(),
                        "tiior").unwrap();
                    let _ = self.builder.build_conditional_branch(is_i, ti_bb, ts_chk);
                    self.builder.position_at_end(ti_bb);
                    {
                        let iv = self.load_i(av);
                        let buf = self.builder.build_call(self.malloc, &[self.ctx.i64_type().const_int(64, false).into()], "ib").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                        let fi = self.builder.build_global_string_ptr("%lld", "fg").unwrap();
                        let _ = self.builder.build_call(self.snprintf, &[buf.into(), self.ctx.i64_type().const_int(64, false).into(), fi.as_pointer_value().into(), iv.into()], "i2s");
                        self.set_str_ptr(slot, buf);
                        let _ = self.builder.build_unconditional_branch(tmerge);
                    }
                    self.builder.position_at_end(ts_chk);
                    let is_s = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_STR as u64, false), "ts").unwrap();
                    let _ = self.builder.build_conditional_branch(is_s, ts_bb, to_bb);
                    self.builder.position_at_end(ts_bb);
                    {
                        self.copy(slot, av);
                        let _ = self.builder.build_unconditional_branch(tmerge);
                    }
                    self.builder.position_at_end(to_bb);
                    {
                        self.set_str_ptr(slot, self.builder.build_global_string_ptr("(x)", "ox").unwrap().as_pointer_value());
                        let _ = self.builder.build_unconditional_branch(tmerge);
                    }
                    self.builder.position_at_end(tmerge);
                } else if name == "to_bool" && args.len() == 1 {
                    let av = self.gen_expr(&args[0])?;
                    let b = self.to_bool_i1(av);
                    self.set_bool(slot, false);
                    let _ = self.builder.build_store(self.gep(slot, 1), self.builder.build_int_z_extend(b, self.ctx.i64_type(), "tbo").unwrap());
                                } else if name == "substr" && args.len() == 3 {
                    let sv = self.gen_expr(&args[0])?;
                    let stv = self.gen_expr(&args[1])?;
                    let lnv = self.gen_expr(&args[2])?;
                    let sp = self.load_p(sv);
                    let slen = self.builder.build_call(self.strlen, &[sp.into()], "sl").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                    let st = self.load_i(stv);
                    let ln = self.load_i(lnv);
                    let zero = self.ctx.i64_type().const_int(0, false);
                    let st_ok = self.builder.build_and(
                        self.builder.build_int_compare(IntPredicate::SGE, st, zero, "sc1").unwrap(),
                        self.builder.build_int_compare(IntPredicate::SLE, st, slen, "sc2").unwrap(), "sc").unwrap();
                    let ln_ok = self.builder.build_int_compare(IntPredicate::SGT, ln, zero, "lc").unwrap();
                    let ok = self.builder.build_and(st_ok, ln_ok, "ok").unwrap();
                    let avail = self.builder.build_int_sub(slen, st, "av").unwrap();
                    let n = self.builder.build_select(
                        self.builder.build_int_compare(IntPredicate::SLT, ln, avail, "n1").unwrap(), ln, avail, "n").unwrap().into_int_value();
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let ok_bb = self.ctx.append_basic_block(parent, "sok");
                    let emp_bb = self.ctx.append_basic_block(parent, "semp");
                    let merge = self.ctx.append_basic_block(parent, "smerge");
                    let _ = self.builder.build_conditional_branch(ok, ok_bb, emp_bb);
                    self.builder.position_at_end(emp_bb);
                    {
                        let es = self.builder.build_global_string_ptr("", "sem").unwrap();
                        self.set_str_ptr(slot, es.as_pointer_value());
                        let _ = self.builder.build_unconditional_branch(merge);
                    }
                    self.builder.position_at_end(ok_bb);
                    {
                        let total = self.builder.build_int_add(n, self.ctx.i64_type().const_int(1, false), "t1").unwrap();
                        let buf = self.builder.build_call(self.malloc, &[total.into()], "sb").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                        let src = unsafe { self.builder.build_gep(self.ctx.i8_type(), sp, &[st], "src") }.unwrap();
                        let _ = self.builder.build_call(self.memcpy, &[buf.into(), src.into(), n.into()], "mc");
                        let end = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[n], "end") }.unwrap();
                        let _ = self.builder.build_store(end, self.ctx.i8_type().const_int(0, false));
                        self.set_str_ptr(slot, buf);
                        let _ = self.builder.build_unconditional_branch(merge);
                    }
                    self.builder.position_at_end(merge);
                } else if name == "str_to_num" && args.len() == 1 {
                    let sv = self.gen_expr(&args[0])?;
                    let sp = self.load_p(sv);
                    let slen = self.builder.build_call(self.strlen, &[sp.into()], "sn_len").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                    let iptr = self.alloc(self.ctx.i64_type(), "sn_i");
                    let _ = self.builder.build_store(iptr, self.ctx.i64_type().const_int(0, false));
                    let isf = self.alloc(self.ctx.bool_type(), "sn_f");
                    let _ = self.builder.build_store(isf, self.ctx.bool_type().const_int(0, false));
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let chk = self.ctx.append_basic_block(parent, "sn_chk");
                    let body = self.ctx.append_basic_block(parent, "sn_bd");
                    let exit = self.ctx.append_basic_block(parent, "sn_ex");
                    let fb = self.ctx.append_basic_block(parent, "sn_fb");
                    let ib = self.ctx.append_basic_block(parent, "sn_ib");
                    let done = self.ctx.append_basic_block(parent, "sn_dn");
                    let _ = self.builder.build_unconditional_branch(chk);
                    self.builder.position_at_end(chk);
                    {
                        let i0 = self.builder.build_load(self.ctx.i64_type(), iptr, "sn_i0").unwrap().into_int_value();
                        let cnd = self.builder.build_int_compare(IntPredicate::SLT, i0, slen, "sn_c").unwrap();
                        let _ = self.builder.build_conditional_branch(cnd, body, exit);
                    }
                    self.builder.position_at_end(body);
                    {
                        let i1 = self.builder.build_load(self.ctx.i64_type(), iptr, "sn_i1").unwrap().into_int_value();
                        let cp = unsafe { self.builder.build_gep(self.ctx.i8_type(), sp, &[i1], "sn_cp").unwrap() };
                        let c = self.builder.build_load(self.ctx.i8_type(), cp, "sn_ch").unwrap().into_int_value();
                        let isdot = self.builder.build_int_compare(IntPredicate::EQ, c, self.ctx.i8_type().const_int(46, false), "sn_d").unwrap();
                        let ise = self.builder.build_int_compare(IntPredicate::EQ, c, self.ctx.i8_type().const_int(101, false), "sn_e").unwrap();
                        let isE = self.builder.build_int_compare(IntPredicate::EQ, c, self.ctx.i8_type().const_int(69, false), "sn_E").unwrap();
                        let isfloat = self.builder.build_or(isdot, self.builder.build_or(ise, isE, "sn_eE").unwrap(), "sn_f2").unwrap();
                        let prevf = self.builder.build_load(self.ctx.bool_type(), isf, "sn_pf").unwrap().into_int_value();
                        let accf = self.builder.build_or(prevf, isfloat, "sn_acc").unwrap();
                        let _ = self.builder.build_store(isf, accf);
                        let i2 = self.builder.build_int_add(i1, self.ctx.i64_type().const_int(1, false), "sn_i2").unwrap();
                        let _ = self.builder.build_store(iptr, i2);
                        let _ = self.builder.build_unconditional_branch(chk);
                    }
                    self.builder.position_at_end(exit);
                    let isf_v = self.builder.build_load(self.ctx.bool_type(), isf, "sn_fv").unwrap().into_int_value();
                    let _ = self.builder.build_conditional_branch(isf_v, fb, ib);
                    self.builder.position_at_end(fb);
                    {
                        let endp = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).ptr_type(inkwell::AddressSpace::from(0)).const_null();
                        let d = self.builder.build_call(self.strtod, &[sp.into(), endp.into()], "sn_fd").unwrap().try_as_basic_value().unwrap_basic().into_float_value();
                        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_FLOAT as u64, false));
                        let _ = self.builder.build_store(self.gep(slot, 1), self.ctx.i64_type().const_int(0, false));
                        let _ = self.builder.build_store(self.gep(slot, 2), d);
                        let _ = self.builder.build_store(self.gep(slot, 3), self.null_ptr());
                        let _ = self.builder.build_unconditional_branch(done);
                    }
                    self.builder.position_at_end(ib);
                    {
                        let endp = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).ptr_type(inkwell::AddressSpace::from(0)).const_null();
                        let l = self.builder.build_call(self.strtoll, &[sp.into(), endp.into(), self.ctx.i32_type().const_int(10, false).into()], "sn_il").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_INT as u64, false));
                        let _ = self.builder.build_store(self.gep(slot, 1), l);
                        let _ = self.builder.build_store(self.gep(slot, 2), self.ctx.f64_type().const_float(0.0));
                        let _ = self.builder.build_store(self.gep(slot, 3), self.null_ptr());
                        let _ = self.builder.build_unconditional_branch(done);
                    }
                    self.builder.position_at_end(done);
                } else if name == "chr" && args.len() == 1 {
                    let cv = self.gen_expr(&args[0])?;
                    let cp = self.load_i(cv);
                    let z0 = self.ctx.i64_type().const_int(0, false);
                    let is1 = self.builder.build_int_compare(IntPredicate::ULT, cp, self.ctx.i64_type().const_int(0x80, false), "cr1").unwrap();
                    let is2 = self.builder.build_int_compare(IntPredicate::ULT, cp, self.ctx.i64_type().const_int(0x800, false), "cr2").unwrap();
                    let is3 = self.builder.build_int_compare(IntPredicate::ULT, cp, self.ctx.i64_type().const_int(0x10000, false), "cr3").unwrap();
                    let nb3 = self.builder.build_select(is3, self.ctx.i64_type().const_int(3, false), self.ctx.i64_type().const_int(4, false), "crnb3").unwrap().into_int_value();
                    let nb2 = self.builder.build_select(is2, self.ctx.i64_type().const_int(2, false), nb3, "crnb2").unwrap().into_int_value();
                    let nb = self.builder.build_select(is1, self.ctx.i64_type().const_int(1, false), nb2, "crnb").unwrap().into_int_value();
                    let tot = self.builder.build_int_add(nb, self.ctx.i64_type().const_int(1, false), "crt").unwrap();
                    let buf = self.builder.build_call(self.malloc, &[tot.into()], "crb").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let c64 = self.ctx.i64_type().const_int(64, false);
                    let c4096 = self.ctx.i64_type().const_int(4096, false);
                    let c262144 = self.ctx.i64_type().const_int(262144, false);
                    let c80 = self.ctx.i64_type().const_int(0x80, false);
                    let cC0 = self.ctx.i64_type().const_int(0xC0, false);
                    let cE0 = self.ctx.i64_type().const_int(0xE0, false);
                    let cF0 = self.ctx.i64_type().const_int(0xF0, false);
                    let sh6 = self.builder.build_int_signed_div(cp, c64, "sh6").unwrap();
                    let sh12 = self.builder.build_int_signed_div(cp, c4096, "sh12").unwrap();
                    let sh18 = self.builder.build_int_signed_div(cp, c262144, "sh18").unwrap();
                    let b0d = self.builder.build_select(is3, self.builder.build_int_add(cE0, sh12, "b0c").unwrap(), self.builder.build_int_add(cF0, sh18, "b0d").unwrap(), "b0d2").unwrap().into_int_value();
                    let b0c = self.builder.build_select(is2, self.builder.build_int_add(cC0, sh6, "b0b").unwrap(), b0d, "b0c2").unwrap().into_int_value();
                    let b0 = self.builder.build_select(is1, cp, b0c, "b0").unwrap().into_int_value();
                    let m0 = self.builder.build_int_signed_rem(cp, c64, "m0").unwrap();
                    let m6 = self.builder.build_int_signed_rem(sh6, c64, "m6").unwrap();
                    let m12 = self.builder.build_int_signed_rem(sh12, c64, "m12").unwrap();
                    let b1d = self.builder.build_select(is3, self.builder.build_int_add(c80, m6, "b1c").unwrap(), self.builder.build_int_add(c80, m12, "b1d").unwrap(), "b1d2").unwrap().into_int_value();
                    let b1c = self.builder.build_select(is2, self.builder.build_int_add(c80, m0, "b1b").unwrap(), b1d, "b1c2").unwrap().into_int_value();
                    let b1 = self.builder.build_select(is1, z0, b1c, "b1").unwrap().into_int_value();
                    let short = self.builder.build_or(is1, is2, "short").unwrap();
                    let b2d = self.builder.build_select(is3, self.builder.build_int_add(c80, m0, "b2c").unwrap(), self.builder.build_int_add(c80, m6, "b2d").unwrap(), "b2d2").unwrap().into_int_value();
                    let b2 = self.builder.build_select(short, z0, b2d, "b2").unwrap().into_int_value();
                    let sh1 = self.builder.build_or(is1, self.builder.build_or(is2, is3, "sh3").unwrap(), "sh1").unwrap();
                    let b3 = self.builder.build_select(sh1, z0, self.builder.build_int_add(c80, m0, "b3d").unwrap(), "b3").unwrap().into_int_value();
                    let _ = self.builder.build_store(buf, self.builder.build_int_truncate(b0, self.ctx.i8_type(), "tr0").unwrap());
                    let _ = self.builder.build_store(unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[self.ctx.i64_type().const_int(1, false)], "b1p").unwrap() }, self.builder.build_int_truncate(b1, self.ctx.i8_type(), "tr1").unwrap());
                    let _ = self.builder.build_store(unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[self.ctx.i64_type().const_int(2, false)], "b2p").unwrap() }, self.builder.build_int_truncate(b2, self.ctx.i8_type(), "tr2").unwrap());
                    let _ = self.builder.build_store(unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[self.ctx.i64_type().const_int(3, false)], "b3p").unwrap() }, self.builder.build_int_truncate(b3, self.ctx.i8_type(), "tr3").unwrap());
                    let _ = self.builder.build_store(unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[nb], "bend").unwrap() }, self.ctx.i8_type().const_int(0, false));
                    self.set_str_ptr(slot, buf);
                                } else if name == "ord" && args.len() == 1 {
                    let cv = self.gen_expr(&args[0])?;
                    let p = self.builder.build_load(self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), self.gep(cv, 3), "osp").unwrap().into_pointer_value();
                    let b0 = self.builder.build_load(self.ctx.i8_type(), p, "ob0").unwrap().into_int_value();
                    let b0i = self.builder.build_int_s_extend(b0, self.ctx.i64_type(), "ob0i").unwrap();
                    let b1 = self.builder.build_load(self.ctx.i8_type(), unsafe { self.builder.build_gep(self.ctx.i8_type(), p, &[self.ctx.i64_type().const_int(1, false)], "ob1p").unwrap() }, "ob1").unwrap().into_int_value();
                    let b1i = self.builder.build_int_s_extend(b1, self.ctx.i64_type(), "ob1i").unwrap();
                    let b2 = self.builder.build_load(self.ctx.i8_type(), unsafe { self.builder.build_gep(self.ctx.i8_type(), p, &[self.ctx.i64_type().const_int(2, false)], "ob2p").unwrap() }, "ob2").unwrap().into_int_value();
                    let b2i = self.builder.build_int_s_extend(b2, self.ctx.i64_type(), "ob2i").unwrap();
                    let b3 = self.builder.build_load(self.ctx.i8_type(), unsafe { self.builder.build_gep(self.ctx.i8_type(), p, &[self.ctx.i64_type().const_int(3, false)], "ob3p").unwrap() }, "ob3").unwrap().into_int_value();
                    let b3i = self.builder.build_int_s_extend(b3, self.ctx.i64_type(), "ob3i").unwrap();
                    let c80 = self.ctx.i64_type().const_int(0x80, false);
                    let cC0 = self.ctx.i64_type().const_int(0xC0, false);
                    let cE0 = self.ctx.i64_type().const_int(0xE0, false);
                    let cF0 = self.ctx.i64_type().const_int(0xF0, false);
                    let c64 = self.ctx.i64_type().const_int(64, false);
                    let c4096 = self.ctx.i64_type().const_int(4096, false);
                    let c262144 = self.ctx.i64_type().const_int(262144, false);
                    let d1 = self.builder.build_int_add(self.builder.build_int_mul(self.builder.build_int_sub(b0i, cC0, "od1a").unwrap(), c64, "od1b").unwrap(), self.builder.build_int_sub(b1i, c80, "od1c").unwrap(), "od1").unwrap();
                    let d2a = self.builder.build_int_add(self.builder.build_int_mul(self.builder.build_int_sub(b0i, cE0, "od2a").unwrap(), c4096, "od2b").unwrap(), self.builder.build_int_mul(self.builder.build_int_sub(b1i, c80, "od2c").unwrap(), c64, "od2d").unwrap(), "od2e").unwrap();
                    let d2 = self.builder.build_int_add(d2a, self.builder.build_int_sub(b2i, c80, "od2f").unwrap(), "od2").unwrap();
                    let d3a = self.builder.build_int_add(self.builder.build_int_mul(self.builder.build_int_sub(b0i, cF0, "od3a").unwrap(), c262144, "od3b").unwrap(), self.builder.build_int_mul(self.builder.build_int_sub(b1i, c80, "od3c").unwrap(), c4096, "od3d").unwrap(), "od3e").unwrap();
                    let d3b = self.builder.build_int_add(d3a, self.builder.build_int_mul(self.builder.build_int_sub(b2i, c80, "od3f").unwrap(), c64, "od3g").unwrap(), "od3h").unwrap();
                    let d3 = self.builder.build_int_add(d3b, self.builder.build_int_sub(b3i, c80, "od3i").unwrap(), "od3").unwrap();
                    let a1 = self.builder.build_int_compare(IntPredicate::ULT, b0i, self.ctx.i64_type().const_int(0x80, false), "oa1").unwrap();
                    let a2 = self.builder.build_int_compare(IntPredicate::ULT, b0i, self.ctx.i64_type().const_int(0xE0, false), "oa2").unwrap();
                    let a3 = self.builder.build_int_compare(IntPredicate::ULT, b0i, self.ctx.i64_type().const_int(0xF0, false), "oa3").unwrap();
                    let c1 = self.builder.build_select(a3, d3, self.ctx.i64_type().const_int(0, false), "oc1").unwrap().into_int_value();
                    let c2 = self.builder.build_select(a2, d2, c1, "oc2").unwrap().into_int_value();
                    let c3 = self.builder.build_select(a1, b0i, c2, "oc3").unwrap().into_int_value();
                    self.set_int(slot, 0);
                    let _ = self.builder.build_store(self.gep(slot, 1), c3);
                } else if name == "input" && args.is_empty() {
                    let buf = self.builder.build_call(self.malloc, &[self.ctx.i64_type().const_int(4096, false).into()], "ib").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let iptr = self.alloc(self.ctx.i64_type(), "ii");
                    let _ = self.builder.build_store(iptr, self.ctx.i64_type().const_int(0, false));
                    let cptr = self.alloc(self.ctx.i32_type(), "icp");
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let inh = self.ctx.append_basic_block(parent, "inh");
                    let inb = self.ctx.append_basic_block(parent, "inb");
                    let inc = self.ctx.append_basic_block(parent, "inc");
                    let ine = self.ctx.append_basic_block(parent, "ine");
                    let ind = self.ctx.append_basic_block(parent, "ind");
                    let ins = self.ctx.append_basic_block(parent, "ins");
                    let _ = self.builder.build_unconditional_branch(inh);
                    self.builder.position_at_end(inh);
                    {
                        let c = self.builder.build_call(self.getchar, &[], "ic").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                        let _ = self.builder.build_store(cptr, c);
                        let is_eof = self.builder.build_int_compare(IntPredicate::EQ, c, self.ctx.i32_type().const_int(-1i32 as u64, false), "ie").unwrap();
                        let _ = self.builder.build_conditional_branch(is_eof, ine, inb);
                    }
                    self.builder.position_at_end(inb);
                    {
                        let c = self.builder.build_load(self.ctx.i32_type(), cptr, "ic2").unwrap().into_int_value();
                        let is_nl = self.builder.build_int_compare(IntPredicate::EQ, c, self.ctx.i32_type().const_int(10, false), "inl").unwrap();
                        let _ = self.builder.build_conditional_branch(is_nl, ind, inc);
                    }
                    self.builder.position_at_end(inc);
                    {
                        let c = self.builder.build_load(self.ctx.i32_type(), cptr, "ic3").unwrap().into_int_value();
                        let i = self.builder.build_load(self.ctx.i64_type(), iptr, "iv").unwrap().into_int_value();
                        let b = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[i], "bp") }.unwrap();
                        let cb = self.builder.build_int_truncate(c, self.ctx.i8_type(), "cb").unwrap();
                        let _ = self.builder.build_store(b, cb);
                        let i1 = self.builder.build_int_add(i, self.ctx.i64_type().const_int(1, false), "i1").unwrap();
                        let _ = self.builder.build_store(iptr, i1);
                        let _ = self.builder.build_unconditional_branch(inh);
                    }
                    self.builder.position_at_end(ine);
                    {
                        // EOF：返回 "__EOF__" 标记（对标解释器 input 的 EOF 行为），供脚本检测退出。
                        // 直接跳 set_str 块，绕过 ind 的 NUL@i 写入（EOF 时 i=0 会清掉标记首字节）
                        for (ci, &cb) in b"__EOF__".iter().enumerate() {
                            let bp = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[self.ctx.i64_type().const_int(ci as u64, false)], "iep") }.unwrap();
                            let _ = self.builder.build_store(bp, self.ctx.i8_type().const_int(cb as u64, false));
                        }
                        let np = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[self.ctx.i64_type().const_int(7, false)], "ien") }.unwrap();
                        let _ = self.builder.build_store(np, self.ctx.i8_type().const_int(0, false));
                        let _ = self.builder.build_unconditional_branch(ins);
                    }
                    self.builder.position_at_end(ind);
                    {
                        let i = self.builder.build_load(self.ctx.i64_type(), iptr, "iv2").unwrap().into_int_value();
                        let b = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[i], "bp2") }.unwrap();
                        let _ = self.builder.build_store(b, self.ctx.i8_type().const_int(0, false));
                        let _ = self.builder.build_unconditional_branch(ins);
                    }
                    self.builder.position_at_end(ins);
                    {
                        self.set_str_ptr(slot, buf);
                    }
                } else if name == "exit" && args.len() <= 1 {
                    let code = if args.is_empty() {
                        self.ctx.i32_type().const_int(0, false)
                    } else {
                        let cv = self.gen_expr(&args[0])?;
                        let iv = self.to_i64(cv);
                        self.builder.build_int_truncate(iv, self.ctx.i32_type(), "exc").unwrap()
                    };
                    let _ = self.builder.build_call(self.exit, &[code.into()], "ex2");
                    self.set_int(slot, 0);
                } else if name == "map" && args.len() == 2 {
                    let arrv = self.gen_expr(&args[0])?;
                    let _ = self.gen_expr(&args[1])?;
                    let cb = self.resolve_callback(&args[1])?;
                    let n = self.load_i(arrv);
                    let pa = self.load_p(arrv);
                    let sz = self.xval_ty.size_of().unwrap();
                    let bytes = self.builder.build_int_mul(n, sz, "mb").unwrap();
                    let out = self.builder.build_call(self.malloc, &[bytes.into()], "mo").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let outp = self.builder.build_pointer_cast(out, self.xval_ptr(), "mop").unwrap();
                    let arrp = self.builder.build_pointer_cast(pa, self.xval_ptr(), "map").unwrap();
                    let iv = self.alloc(self.ctx.i64_type(), "mi");
                    let _ = self.builder.build_store(iv, self.ctx.i64_type().const_int(0, false));
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let mh = self.ctx.append_basic_block(parent, "mh");
                    let mb = self.ctx.append_basic_block(parent, "mb");
                    let md = self.ctx.append_basic_block(parent, "md");
                    let _ = self.builder.build_unconditional_branch(mh);
                    self.builder.position_at_end(mh);
                    let i = self.builder.build_load(self.ctx.i64_type(), iv, "mi2").unwrap().into_int_value();
                    let cond = self.builder.build_int_compare(IntPredicate::SLT, i, n, "mc").unwrap();
                    let _ = self.builder.build_conditional_branch(cond, mb, md);
                    self.builder.position_at_end(mb);
                    {
                        let el = unsafe { self.builder.build_gep(self.xval_ty, arrp, &[i], "mel") }.unwrap();
                        let call = match &cb {
                            Cb::Static(fv, capts) => {
                                let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = vec![el.into()];
                                for (_, cs) in capts { cargs.push((*cs).into()); }
                                self.builder.build_call(*fv, &cargs, "mcall").unwrap()
                            }
                            Cb::Dyn(obj) => {
                                let fptr = self.load_obj_fptr(*obj);
                                let fnty = self.xval_ptr().fn_type(&[self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(), self.xval_ptr().into()], false);
                                self.builder.build_indirect_call(fnty, fptr, &[(*obj).into(), el.into()], "mcall").unwrap()
                            }
                        };
                        let rv = call.try_as_basic_value().unwrap_basic().into_pointer_value();
                        let oel = unsafe { self.builder.build_gep(self.xval_ty, outp, &[i], "moel") }.unwrap();
                        self.copy(oel, rv);
                        let i1 = self.builder.build_int_add(i, self.ctx.i64_type().const_int(1, false), "mi3").unwrap();
                        let _ = self.builder.build_store(iv, i1);
                        let _ = self.builder.build_unconditional_branch(mh);
                    }
                    self.builder.position_at_end(md);
                    self.set_array(slot, outp, n);
                } else if name == "reduce" && args.len() == 3 {
                    let arrv = self.gen_expr(&args[0])?;
                    let _ = self.gen_expr(&args[1])?;
                    let cb = self.resolve_callback(&args[1])?;
                    let initv = self.gen_expr(&args[2])?;
                    let n = self.load_i(arrv);
                    let pa = self.load_p(arrv);
                    let arrp = self.builder.build_pointer_cast(pa, self.xval_ptr(), "rap").unwrap();
                    let acc = self.alloc(self.xval_ty, "racc");
                    self.copy(acc, initv);
                    let iv = self.alloc(self.ctx.i64_type(), "ri");
                    let _ = self.builder.build_store(iv, self.ctx.i64_type().const_int(0, false));
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let rh = self.ctx.append_basic_block(parent, "rh");
                    let rb = self.ctx.append_basic_block(parent, "rb");
                    let rd = self.ctx.append_basic_block(parent, "rd");
                    let _ = self.builder.build_unconditional_branch(rh);
                    self.builder.position_at_end(rh);
                    let i = self.builder.build_load(self.ctx.i64_type(), iv, "ri2").unwrap().into_int_value();
                    let cond = self.builder.build_int_compare(IntPredicate::SLT, i, n, "rc").unwrap();
                    let _ = self.builder.build_conditional_branch(cond, rb, rd);
                    self.builder.position_at_end(rb);
                    {
                        let el = unsafe { self.builder.build_gep(self.xval_ty, arrp, &[i], "rel") }.unwrap();
                        let call = match &cb {
                            Cb::Static(fv, capts) => {
                                let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = vec![acc.into(), el.into()];
                                for (_, cs) in capts { cargs.push((*cs).into()); }
                                self.builder.build_call(*fv, &cargs, "rcall").unwrap()
                            }
                            Cb::Dyn(obj) => {
                                let fptr = self.load_obj_fptr(*obj);
                                let fnty = self.xval_ptr().fn_type(&[self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(), self.xval_ptr().into(), self.xval_ptr().into()], false);
                                self.builder.build_indirect_call(fnty, fptr, &[(*obj).into(), acc.into(), el.into()], "rcall").unwrap()
                            }
                        };
                        let rv = call.try_as_basic_value().unwrap_basic().into_pointer_value();
                        self.copy(acc, rv);
                        let i1 = self.builder.build_int_add(i, self.ctx.i64_type().const_int(1, false), "ri3").unwrap();
                        let _ = self.builder.build_store(iv, i1);
                        let _ = self.builder.build_unconditional_branch(rh);
                    }
                    self.builder.position_at_end(rd);
                    self.copy(slot, acc);
                } else if name == "filter" && args.len() == 2 {
                    let arrv = self.gen_expr(&args[0])?;
                    let _ = self.gen_expr(&args[1])?;
                    let cb = self.resolve_callback(&args[1])?;
                    let n = self.load_i(arrv);
                    let pa = self.load_p(arrv);
                    let arrp = self.builder.build_pointer_cast(pa, self.xval_ptr(), "fap").unwrap();
                    let cnt = self.alloc(self.ctx.i64_type(), "fc");
                    let _ = self.builder.build_store(cnt, self.ctx.i64_type().const_int(0, false));
                    let iv = self.alloc(self.ctx.i64_type(), "fi");
                    let _ = self.builder.build_store(iv, self.ctx.i64_type().const_int(0, false));
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let f1h = self.ctx.append_basic_block(parent, "f1h");
                    let f1b = self.ctx.append_basic_block(parent, "f1b");
                    let f1d = self.ctx.append_basic_block(parent, "f1d");
                    let _ = self.builder.build_unconditional_branch(f1h);
                    self.builder.position_at_end(f1h);
                    let i = self.builder.build_load(self.ctx.i64_type(), iv, "fi2").unwrap().into_int_value();
                    let cond = self.builder.build_int_compare(IntPredicate::SLT, i, n, "fc2").unwrap();
                    let _ = self.builder.build_conditional_branch(cond, f1b, f1d);
                    self.builder.position_at_end(f1b);
                    {
                        let el = unsafe { self.builder.build_gep(self.xval_ty, arrp, &[i], "fel") }.unwrap();
                        let call = match &cb {
                            Cb::Static(fv, capts) => {
                                let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = vec![el.into()];
                                for (_, cs) in capts { cargs.push((*cs).into()); }
                                self.builder.build_call(*fv, &cargs, "fcall").unwrap()
                            }
                            Cb::Dyn(obj) => {
                                let fptr = self.load_obj_fptr(*obj);
                                let fnty = self.xval_ptr().fn_type(&[self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(), self.xval_ptr().into()], false);
                                self.builder.build_indirect_call(fnty, fptr, &[(*obj).into(), el.into()], "fcall").unwrap()
                            }
                        };
                        let rv = call.try_as_basic_value().unwrap_basic().into_pointer_value();
                        let b = self.to_bool_i1(rv);
                        let f1t = self.ctx.append_basic_block(parent, "f1t");
                        let f1n = self.ctx.append_basic_block(parent, "f1n");
                        let f1c = self.ctx.append_basic_block(parent, "f1c");
                        let _ = self.builder.build_conditional_branch(b, f1t, f1n);
                        self.builder.position_at_end(f1t);
                        {
                            let c0 = self.builder.build_load(self.ctx.i64_type(), cnt, "fct").unwrap().into_int_value();
                            let c1 = self.builder.build_int_add(c0, self.ctx.i64_type().const_int(1, false), "fc1").unwrap();
                            let _ = self.builder.build_store(cnt, c1);
                            let _ = self.builder.build_unconditional_branch(f1c);
                        }
                        self.builder.position_at_end(f1n);
                        {
                            let _ = self.builder.build_unconditional_branch(f1c);
                        }
                        self.builder.position_at_end(f1c);
                        {
                            let i1 = self.builder.build_int_add(i, self.ctx.i64_type().const_int(1, false), "fi3").unwrap();
                            let _ = self.builder.build_store(iv, i1);
                            let _ = self.builder.build_unconditional_branch(f1h);
                        }
                    }
                    self.builder.position_at_end(f1d);
                    let n2 = self.builder.build_load(self.ctx.i64_type(), cnt, "fc2").unwrap().into_int_value();
                    let sz = self.xval_ty.size_of().unwrap();
                    let bytes = self.builder.build_int_mul(n2, sz, "fb").unwrap();
                    let out = self.builder.build_call(self.malloc, &[bytes.into()], "fo").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let outp = self.builder.build_pointer_cast(out, self.xval_ptr(), "fop").unwrap();
                    let oiv = self.alloc(self.ctx.i64_type(), "foi");
                    let _ = self.builder.build_store(oiv, self.ctx.i64_type().const_int(0, false));
                    let civ = self.alloc(self.ctx.i64_type(), "fci");
                    let _ = self.builder.build_store(civ, self.ctx.i64_type().const_int(0, false));
                    let f2h = self.ctx.append_basic_block(parent, "f2h");
                    let f2b = self.ctx.append_basic_block(parent, "f2b");
                    let f2d = self.ctx.append_basic_block(parent, "f2d");
                    let _ = self.builder.build_unconditional_branch(f2h);
                    self.builder.position_at_end(f2h);
                    let i2 = self.builder.build_load(self.ctx.i64_type(), oiv, "foi2").unwrap().into_int_value();
                    let cond2 = self.builder.build_int_compare(IntPredicate::SLT, i2, n, "fc3").unwrap();
                    let _ = self.builder.build_conditional_branch(cond2, f2b, f2d);
                    self.builder.position_at_end(f2b);
                    {
                        let el2 = unsafe { self.builder.build_gep(self.xval_ty, arrp, &[i2], "fel2") }.unwrap();
                        let call = match &cb {
                            Cb::Static(fv, capts) => {
                                let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = vec![el2.into()];
                                for (_, cs) in capts { cargs.push((*cs).into()); }
                                self.builder.build_call(*fv, &cargs, "fcall2").unwrap()
                            }
                            Cb::Dyn(obj) => {
                                let fptr = self.load_obj_fptr(*obj);
                                let fnty = self.xval_ptr().fn_type(&[self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into(), self.xval_ptr().into()], false);
                                self.builder.build_indirect_call(fnty, fptr, &[(*obj).into(), el2.into()], "fcall2").unwrap()
                            }
                        };
                        let rv2 = call.try_as_basic_value().unwrap_basic().into_pointer_value();
                        let b2 = self.to_bool_i1(rv2);
                        let f2t = self.ctx.append_basic_block(parent, "f2t");
                        let f2n = self.ctx.append_basic_block(parent, "f2n");
                        let f2c = self.ctx.append_basic_block(parent, "f2c");
                        let _ = self.builder.build_conditional_branch(b2, f2t, f2n);
                        self.builder.position_at_end(f2t);
                        {
                            let cj = self.builder.build_load(self.ctx.i64_type(), civ, "fcj").unwrap().into_int_value();
                            let oel = unsafe { self.builder.build_gep(self.xval_ty, outp, &[cj], "foel") }.unwrap();
                            self.copy(oel, el2);
                            let cj1 = self.builder.build_int_add(cj, self.ctx.i64_type().const_int(1, false), "fcj1").unwrap();
                            let _ = self.builder.build_store(civ, cj1);
                            let _ = self.builder.build_unconditional_branch(f2c);
                        }
                        self.builder.position_at_end(f2n);
                        {
                            let _ = self.builder.build_unconditional_branch(f2c);
                        }
                        self.builder.position_at_end(f2c);
                        {
                            let i3 = self.builder.build_int_add(i2, self.ctx.i64_type().const_int(1, false), "foi3").unwrap();
                            let _ = self.builder.build_store(oiv, i3);
                            let _ = self.builder.build_unconditional_branch(f2h);
                        }
                    }
                    self.builder.position_at_end(f2d);
                    self.set_array(slot, outp, n2);
                } else if name == "sort" && args.len() == 1 {
                    let arrv = self.gen_expr(&args[0])?;
                    let n = self.load_i(arrv);
                    let pa = self.load_p(arrv);
                    let arrp = self.builder.build_pointer_cast(pa, self.xval_ptr(), "sap").unwrap();
                    let sz = self.xval_ty.size_of().unwrap();
                    let bytes = self.builder.build_int_mul(n, sz, "sb").unwrap();
                    let out = self.builder.build_call(self.malloc, &[bytes.into()], "so").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let outp = self.builder.build_pointer_cast(out, self.xval_ptr(), "sop").unwrap();
                    let arrp8 = self.builder.build_pointer_cast(arrp, self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), "sap8").unwrap();
                    let outp8 = self.builder.build_pointer_cast(outp, self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), "sop8").unwrap();
                    let _ = self.builder.build_call(self.memcpy, &[outp8.into(), arrp8.into(), bytes.into()], "scp");
                    let iv = self.alloc(self.ctx.i64_type(), "si");
                    let _ = self.builder.build_store(iv, self.ctx.i64_type().const_int(1, false));
                    let key = self.alloc(self.xval_ty, "sk");
                    let jv = self.alloc(self.ctx.i64_type(), "sj");
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let s1h = self.ctx.append_basic_block(parent, "s1h");
                    let s1b = self.ctx.append_basic_block(parent, "s1b");
                    let s1d = self.ctx.append_basic_block(parent, "s1d");
                    let _ = self.builder.build_unconditional_branch(s1h);
                    self.builder.position_at_end(s1h);
                    let i = self.builder.build_load(self.ctx.i64_type(), iv, "si2").unwrap().into_int_value();
                    let cond = self.builder.build_int_compare(IntPredicate::SLT, i, n, "sc").unwrap();
                    let _ = self.builder.build_conditional_branch(cond, s1b, s1d);
                    self.builder.position_at_end(s1b);
                    {
                        let ei = unsafe { self.builder.build_gep(self.xval_ty, outp, &[i], "sei") }.unwrap();
                        self.copy(key, ei);
                        let j0 = self.builder.build_int_sub(i, self.ctx.i64_type().const_int(1, false), "sj0").unwrap();
                        let _ = self.builder.build_store(jv, j0);
                        let s2h = self.ctx.append_basic_block(parent, "s2h");
                        let s2c = self.ctx.append_basic_block(parent, "s2c");
                        let s2b = self.ctx.append_basic_block(parent, "s2b");
                        let s2d = self.ctx.append_basic_block(parent, "s2d");
                        let _ = self.builder.build_unconditional_branch(s2h);
                        self.builder.position_at_end(s2h);
                        let j = self.builder.build_load(self.ctx.i64_type(), jv, "sj2").unwrap().into_int_value();
                        let jge0 = self.builder.build_int_compare(IntPredicate::SGE, j, self.ctx.i64_type().const_int(0, false), "sjg").unwrap();
                        let _ = self.builder.build_conditional_branch(jge0, s2c, s2d);
                        self.builder.position_at_end(s2c);
                        {
                            let ej = unsafe { self.builder.build_gep(self.xval_ty, outp, &[j], "sej") }.unwrap();
                            let f1 = self.to_f64(ej);
                            let f2 = self.to_f64(key);
                            let gt = self.builder.build_float_compare(FloatPredicate::OGT, f1, f2, "sgt").unwrap();
                            let _ = self.builder.build_conditional_branch(gt, s2b, s2d);
                        }
                        self.builder.position_at_end(s2b);
                        {
                            let j1 = self.builder.build_int_add(j, self.ctx.i64_type().const_int(1, false), "sj1").unwrap();
                            let ej1 = unsafe { self.builder.build_gep(self.xval_ty, outp, &[j1], "sej1") }.unwrap();
                            let ej = unsafe { self.builder.build_gep(self.xval_ty, outp, &[j], "sej2") }.unwrap();
                            self.copy(ej1, ej);
                            let jm = self.builder.build_int_sub(j, self.ctx.i64_type().const_int(1, false), "sjm").unwrap();
                            let _ = self.builder.build_store(jv, jm);
                            let _ = self.builder.build_unconditional_branch(s2h);
                        }
                        self.builder.position_at_end(s2d);
                        {
                            let jf = self.builder.build_load(self.ctx.i64_type(), jv, "sjf").unwrap().into_int_value();
                            let jf1 = self.builder.build_int_add(jf, self.ctx.i64_type().const_int(1, false), "sjf1").unwrap();
                            let ejf = unsafe { self.builder.build_gep(self.xval_ty, outp, &[jf1], "sejf") }.unwrap();
                            self.copy(ejf, key);
                            let i1 = self.builder.build_int_add(i, self.ctx.i64_type().const_int(1, false), "si3").unwrap();
                            let _ = self.builder.build_store(iv, i1);
                            let _ = self.builder.build_unconditional_branch(s1h);
                        }
                    }
                    self.builder.position_at_end(s1d);
                    self.set_array(slot, outp, n);
                } else if name == "join" && args.len() == 2 {
                    let arrv = self.gen_expr(&args[0])?;
                    let sepv = self.gen_expr(&args[1])?;
                    let n = self.load_i(arrv);
                    let pa = self.load_p(arrv);
                    let arrp = self.builder.build_pointer_cast(pa, self.xval_ptr(), "jap").unwrap();
                    let sep = self.load_p(sepv);
                    let sepl = self.builder.build_call(self.strlen, &[sep.into()], "jsl").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                    let total = self.alloc(self.ctx.i64_type(), "jt");
                    let _ = self.builder.build_store(total, self.ctx.i64_type().const_int(0, false));
                    let iv = self.alloc(self.ctx.i64_type(), "ji");
                    let _ = self.builder.build_store(iv, self.ctx.i64_type().const_int(0, false));
                    let lv = self.alloc(self.ctx.i64_type(), "jl");
                    let jbuf = self.alloc(self.ctx.i8_type().array_type(32), "jbuf");
                    let jbufp = self.builder.build_pointer_cast(jbuf, self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), "jbufp").unwrap();
                    let jfmt = self.builder.build_global_string_ptr("%lld", "jfmt").unwrap();
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let j1h = self.ctx.append_basic_block(parent, "j1h");
                    let j1b = self.ctx.append_basic_block(parent, "j1b");
                    let j1d = self.ctx.append_basic_block(parent, "j1d");
                    let _ = self.builder.build_unconditional_branch(j1h);
                    self.builder.position_at_end(j1h);
                    let i = self.builder.build_load(self.ctx.i64_type(), iv, "ji2").unwrap().into_int_value();
                    let cond = self.builder.build_int_compare(IntPredicate::SLT, i, n, "jc").unwrap();
                    let _ = self.builder.build_conditional_branch(cond, j1b, j1d);
                    self.builder.position_at_end(j1b);
                    {
                        let el = unsafe { self.builder.build_gep(self.xval_ty, arrp, &[i], "jel") }.unwrap();
                        let et = self.tag(el);
                        let is_s = self.builder.build_int_compare(IntPredicate::EQ, et, self.ctx.i32_type().const_int(T_STR as u64, false), "jes").unwrap();
                        let j1sb = self.ctx.append_basic_block(parent, "j1sb");
                        let j1ob = self.ctx.append_basic_block(parent, "j1ob");
                        let j1m = self.ctx.append_basic_block(parent, "j1m");
                        let _ = self.builder.build_conditional_branch(is_s, j1sb, j1ob);
                        self.builder.position_at_end(j1sb);
                        {
                            let ep = self.load_p(el);
                            let ll = self.builder.build_call(self.strlen, &[ep.into()], "jll").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                            let _ = self.builder.build_store(lv, ll);
                            let _ = self.builder.build_unconditional_branch(j1m);
                        }
                        self.builder.position_at_end(j1ob);
                        {
                            let is_int = self.builder.build_int_compare(IntPredicate::EQ, et, self.ctx.i32_type().const_int(T_INT as u64, false), "jii").unwrap();
                            let j1ib = self.ctx.append_basic_block(parent, "j1ib");
                            let j1ob2 = self.ctx.append_basic_block(parent, "j1ob2");
                            let j1im = self.ctx.append_basic_block(parent, "j1im");
                            let _ = self.builder.build_conditional_branch(is_int, j1ib, j1ob2);
                            self.builder.position_at_end(j1ib);
                            {
                                let iv1 = self.load_i(el);
                                let r1 = self.builder.build_call(self.snprintf, &[jbufp.into(), self.ctx.i64_type().const_int(32, false).into(), jfmt.as_pointer_value().into(), iv1.into()], "jir").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                                let r1b = self.builder.build_int_z_extend(r1, self.ctx.i64_type(), "jirb").unwrap();
                                let _ = self.builder.build_store(lv, r1b);
                                let _ = self.builder.build_unconditional_branch(j1im);
                            }
                            self.builder.position_at_end(j1ob2);
                            {
                                let _ = self.builder.build_store(lv, self.ctx.i64_type().const_int(1, false));
                                let _ = self.builder.build_unconditional_branch(j1im);
                            }
                            self.builder.position_at_end(j1im);
                            let _ = self.builder.build_unconditional_branch(j1m);
                        }
                        self.builder.position_at_end(j1m);
                        {
                            let ll = self.builder.build_load(self.ctx.i64_type(), lv, "jll2").unwrap().into_int_value();
                            let t0 = self.builder.build_load(self.ctx.i64_type(), total, "jt0").unwrap().into_int_value();
                            let t1 = self.builder.build_int_add(t0, ll, "jt1").unwrap();
                            let ipos = self.builder.build_int_compare(IntPredicate::SGT, i, self.ctx.i64_type().const_int(0, false), "jip").unwrap();
                            let sepl2 = self.builder.build_select(ipos, sepl, self.ctx.i64_type().const_int(0, false), "jsp").unwrap().into_int_value();
                            let t2 = self.builder.build_int_add(t1, sepl2, "jt2").unwrap();
                            let _ = self.builder.build_store(total, t2);
                            let i1 = self.builder.build_int_add(i, self.ctx.i64_type().const_int(1, false), "ji3").unwrap();
                            let _ = self.builder.build_store(iv, i1);
                            let _ = self.builder.build_unconditional_branch(j1h);
                        }
                    }
                    self.builder.position_at_end(j1d);
                    let tl = self.builder.build_load(self.ctx.i64_type(), total, "jtl").unwrap().into_int_value();
                    let bytes = self.builder.build_int_add(tl, self.ctx.i64_type().const_int(1, false), "jb").unwrap();
                    let buf = self.builder.build_call(self.malloc, &[bytes.into()], "jb2").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let pos = self.alloc(self.ctx.i64_type(), "jp");
                    let _ = self.builder.build_store(pos, self.ctx.i64_type().const_int(0, false));
                    let oiv = self.alloc(self.ctx.i64_type(), "joi");
                    let _ = self.builder.build_store(oiv, self.ctx.i64_type().const_int(0, false));
                    let j2h = self.ctx.append_basic_block(parent, "j2h");
                    let j2b = self.ctx.append_basic_block(parent, "j2b");
                    let j2d = self.ctx.append_basic_block(parent, "j2d");
                    let _ = self.builder.build_unconditional_branch(j2h);
                    self.builder.position_at_end(j2h);
                    let i2 = self.builder.build_load(self.ctx.i64_type(), oiv, "joi2").unwrap().into_int_value();
                    let cond2 = self.builder.build_int_compare(IntPredicate::SLT, i2, n, "jc2").unwrap();
                    let _ = self.builder.build_conditional_branch(cond2, j2b, j2d);
                    self.builder.position_at_end(j2b);
                    {
                        let i8t = self.ctx.i8_type();
                        let ip2 = self.builder.build_int_compare(IntPredicate::SGT, i2, self.ctx.i64_type().const_int(0, false), "jip2").unwrap();
                        let j2sep = self.ctx.append_basic_block(parent, "j2sep");
                        let j2ns = self.ctx.append_basic_block(parent, "j2ns");
                        let j2el = self.ctx.append_basic_block(parent, "j2el");
                        let _ = self.builder.build_conditional_branch(ip2, j2sep, j2ns);
                        self.builder.position_at_end(j2sep);
                        {
                            let pcur = self.builder.build_load(self.ctx.i64_type(), pos, "jpo").unwrap().into_int_value();
                            let dst = unsafe { self.builder.build_gep(i8t, buf, &[pcur], "jdst") }.unwrap();
                            let _ = self.builder.build_call(self.memcpy, &[dst.into(), sep.into(), sepl.into()], "jcp");
                            let p2 = self.builder.build_int_add(pcur, sepl, "jp2").unwrap();
                            let _ = self.builder.build_store(pos, p2);
                            let _ = self.builder.build_unconditional_branch(j2el);
                        }
                        self.builder.position_at_end(j2ns);
                        {
                            let _ = self.builder.build_unconditional_branch(j2el);
                        }
                        self.builder.position_at_end(j2el);
                        {
                            let el2 = unsafe { self.builder.build_gep(self.xval_ty, arrp, &[i2], "jel2") }.unwrap();
                            let et2 = self.tag(el2);
                            let is_s2 = self.builder.build_int_compare(IntPredicate::EQ, et2, self.ctx.i32_type().const_int(T_STR as u64, false), "jes2").unwrap();
                            let j2sb = self.ctx.append_basic_block(parent, "j2sb");
                            let j2ob = self.ctx.append_basic_block(parent, "j2ob");
                            let j2m = self.ctx.append_basic_block(parent, "j2m");
                            let _ = self.builder.build_conditional_branch(is_s2, j2sb, j2ob);
                            self.builder.position_at_end(j2sb);
                            {
                                let ep2 = self.load_p(el2);
                                let l2 = self.builder.build_call(self.strlen, &[ep2.into()], "jl2").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                                let pcur2 = self.builder.build_load(self.ctx.i64_type(), pos, "jpo2").unwrap().into_int_value();
                                let dst2 = unsafe { self.builder.build_gep(i8t, buf, &[pcur2], "jdst2") }.unwrap();
                                let _ = self.builder.build_call(self.memcpy, &[dst2.into(), ep2.into(), l2.into()], "jcp2");
                                let p3 = self.builder.build_int_add(pcur2, l2, "jp3").unwrap();
                                let _ = self.builder.build_store(pos, p3);
                                let _ = self.builder.build_unconditional_branch(j2m);
                            }
                            self.builder.position_at_end(j2ob);
                            {
                                let is_int2 = self.builder.build_int_compare(IntPredicate::EQ, et2, self.ctx.i32_type().const_int(T_INT as u64, false), "jii2").unwrap();
                                let j2ib = self.ctx.append_basic_block(parent, "j2ib");
                                let j2ob2 = self.ctx.append_basic_block(parent, "j2ob2");
                                let j2im = self.ctx.append_basic_block(parent, "j2im");
                                let _ = self.builder.build_conditional_branch(is_int2, j2ib, j2ob2);
                                self.builder.position_at_end(j2ib);
                                {
                                    let iv2 = self.load_i(el2);
                                    let r2 = self.builder.build_call(self.snprintf, &[jbufp.into(), self.ctx.i64_type().const_int(32, false).into(), jfmt.as_pointer_value().into(), iv2.into()], "jir2").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                                    let r2b = self.builder.build_int_z_extend(r2, self.ctx.i64_type(), "jir2b").unwrap();
                                    let pcur4 = self.builder.build_load(self.ctx.i64_type(), pos, "jpo4").unwrap().into_int_value();
                                    let dst4 = unsafe { self.builder.build_gep(i8t, buf, &[pcur4], "jdst4") }.unwrap();
                                    let _ = self.builder.build_call(self.memcpy, &[dst4.into(), jbufp.into(), r2b.into()], "jcp4");
                                    let p5 = self.builder.build_int_add(pcur4, r2b, "jp5").unwrap();
                                    let _ = self.builder.build_store(pos, p5);
                                    let _ = self.builder.build_unconditional_branch(j2im);
                                }
                                self.builder.position_at_end(j2ob2);
                                {
                                    let q = self.builder.build_global_string_ptr("?", "jq").unwrap();
                                    let pcur3 = self.builder.build_load(self.ctx.i64_type(), pos, "jpo3").unwrap().into_int_value();
                                    let dst3 = unsafe { self.builder.build_gep(i8t, buf, &[pcur3], "jdst3") }.unwrap();
                                    let _ = self.builder.build_call(self.memcpy, &[dst3.into(), q.as_pointer_value().into(), self.ctx.i64_type().const_int(1, false).into()], "jcp3");
                                    let p4 = self.builder.build_int_add(pcur3, self.ctx.i64_type().const_int(1, false), "jp4").unwrap();
                                    let _ = self.builder.build_store(pos, p4);
                                    let _ = self.builder.build_unconditional_branch(j2im);
                                }
                                self.builder.position_at_end(j2im);
                                let _ = self.builder.build_unconditional_branch(j2m);
                            }
                            self.builder.position_at_end(j2m);
                            {
                                let i3 = self.builder.build_int_add(i2, self.ctx.i64_type().const_int(1, false), "joi3").unwrap();
                                let _ = self.builder.build_store(oiv, i3);
                                let _ = self.builder.build_unconditional_branch(j2h);
                            }
                        }
                    }
                    self.builder.position_at_end(j2d);
                    let pe = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[tl], "jend") }.unwrap();
                    let _ = self.builder.build_store(pe, self.ctx.i8_type().const_int(0, false));
                    self.set_str_ptr(slot, buf);
                } else if name == "dict_copy" && args.len() == 1 {
                    // dict_copy(d) 浅拷贝：新建缓冲，整体 memcpy（键/值指针共享，对标解释器 Rc 克隆）
                    let av = self.gen_expr(&args[0])?;
                    let at = self.tag(av);
                    let isd = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_DICT as u64, false), "dcpsd").unwrap();
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let d_bb = self.ctx.append_basic_block(parent, "dcpd");
                    let e_bb = self.ctx.append_basic_block(parent, "dcpe");
                    let m_bb = self.ctx.append_basic_block(parent, "dcpm");
                    let _ = self.builder.build_conditional_branch(isd, d_bb, e_bb);
                    self.builder.position_at_end(d_bb);
                    {
                        let dp = self.load_p(av);
                        let db = self.builder.build_pointer_cast(dp, self.ctx.i64_type().ptr_type(inkwell::AddressSpace::from(0)), "dcpc").unwrap();
                        let cnt = self.builder.build_load(self.ctx.i64_type(), db, "dcpc2").unwrap().into_int_value();
                        let bytes = self.builder.build_int_add(self.ctx.i64_type().const_int(16, false), self.builder.build_int_mul(cnt, self.ctx.i64_type().const_int(40, false), "dcpc3").unwrap(), "dcpc4").unwrap();
                        let nd = self.builder.build_call(self.malloc, &[bytes.into()], "dcpn").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                        let _ = self.builder.build_call(self.memcpy, &[nd.into(), dp.into(), bytes.into()], "dcpm2");
                        self.set_dict(slot, nd);
                        let _ = self.builder.build_unconditional_branch(m_bb);
                    }
                    self.builder.position_at_end(e_bb);
                    {
                        let msg = self.builder.build_global_string_ptr("Error: dict_copy 参数必须是 dict\n", "dcpe2").unwrap();
                        let _ = self.builder.build_call(self.printf, &[msg.as_pointer_value().into()], "dcpe3");
                        let _ = self.builder.build_call(self.exit, &[self.ctx.i32_type().const_int(1, false).into()], "dcpe4");
                        let _ = self.builder.build_unreachable();
                    }
                    self.builder.position_at_end(m_bb);
                } else if name == "dict_deepcopy" && args.len() == 1 {
                    // dict_deepcopy(d) 深拷贝：调用 __dcopy 递归复制（dict/array 深拷贝，标量按值）
                    let av = self.gen_expr(&args[0])?;
                    let at = self.tag(av);
                    let isd = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_DICT as u64, false), "dcdsd").unwrap();
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let d_bb = self.ctx.append_basic_block(parent, "dcdd");
                    let e_bb = self.ctx.append_basic_block(parent, "dcde");
                    let m_bb = self.ctx.append_basic_block(parent, "dcdm");
                    let _ = self.builder.build_conditional_branch(isd, d_bb, e_bb);
                    self.builder.position_at_end(d_bb);
                    {
                        let nv = self.builder.build_call(self.dcopy, &[av.into()], "dcdn2").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                        self.copy(slot, nv);
                        let _ = self.builder.build_unconditional_branch(m_bb);
                    }
                    self.builder.position_at_end(e_bb);
                    {
                        let msg = self.builder.build_global_string_ptr("Error: dict_deepcopy 参数必须是 dict\n", "dcde2").unwrap();
                        let _ = self.builder.build_call(self.printf, &[msg.as_pointer_value().into()], "dcde3");
                        let _ = self.builder.build_call(self.exit, &[self.ctx.i32_type().const_int(1, false).into()], "dcde4");
                        let _ = self.builder.build_unreachable();
                    }
                    self.builder.position_at_end(m_bb);
                } else if name == "keys" && args.len() == 1 {
                    // keys(d) 返回键字符串数组（对标解释器 keys 内置）
                    let av = self.gen_expr(&args[0])?;
                    let at = self.tag(av);
                    let isd = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_DICT as u64, false), "kysd").unwrap();
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let d_bb = self.ctx.append_basic_block(parent, "kysd2");
                    let e_bb = self.ctx.append_basic_block(parent, "kyse");
                    let m_bb = self.ctx.append_basic_block(parent, "kysm");
                    let _ = self.builder.build_conditional_branch(isd, d_bb, e_bb);
                    self.builder.position_at_end(d_bb);
                    {
                        let i8ty = self.ctx.i8_type();
                        let i64ty = self.ctx.i64_type();
                        let dp = self.load_p(av);
                        let db = self.builder.build_pointer_cast(dp, i64ty.ptr_type(inkwell::AddressSpace::from(0)), "kysc").unwrap();
                        let cnt = self.builder.build_load(i64ty, db, "kysn").unwrap().into_int_value();
                        let bytes = self.builder.build_int_mul(cnt, i64ty.const_int(32, false), "kysb").unwrap();
                        let raw = self.builder.build_call(self.malloc, &[bytes.into()], "kysm2").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                        let bufx = self.builder.build_pointer_cast(raw, self.xval_ptr(), "kysx").unwrap();
                        let iv = self.alloc(i64ty, "kysi");
                        let _ = self.builder.build_store(iv, i64ty.const_int(0, false));
                        let head = self.ctx.append_basic_block(parent, "kysh");
                        let body = self.ctx.append_basic_block(parent, "kysb2");
                        let inc = self.ctx.append_basic_block(parent, "kysi2");
                        let done = self.ctx.append_basic_block(parent, "kysd3");
                        let _ = self.builder.build_unconditional_branch(head);
                        self.builder.position_at_end(head);
                        let cur = self.builder.build_load(i64ty, iv, "kysc2").unwrap().into_int_value();
                        let cond = self.builder.build_int_compare(IntPredicate::SLT, cur, cnt, "kysc3").unwrap();
                        let _ = self.builder.build_conditional_branch(cond, body, done);
                        self.builder.position_at_end(body);
                        {
                            let off = self.builder.build_int_add(i64ty.const_int(16, false), self.builder.build_int_mul(cur, i64ty.const_int(40, false), "kyso").unwrap(), "kyso2").unwrap();
                            let entry = unsafe { self.builder.build_gep(i8ty, dp, &[off], "kyse2").unwrap() };
                            let keyp = self.builder.build_load(i8ty.ptr_type(inkwell::AddressSpace::from(0)), entry, "kysk").unwrap().into_pointer_value();
                            let el = unsafe { self.builder.build_gep(self.xval_ty, bufx, &[cur], "kyse3").unwrap() };
                            let _ = self.builder.build_store(self.gep(el, 0), self.ctx.i32_type().const_int(T_STR as u64, false));
                            let _ = self.builder.build_store(self.gep(el, 1), i64ty.const_int(0, false));
                            let _ = self.builder.build_store(self.gep(el, 3), keyp);
                            let ni = self.builder.build_int_add(cur, i64ty.const_int(1, false), "kysn2").unwrap();
                            let _ = self.builder.build_store(iv, ni);
                            let _ = self.builder.build_unconditional_branch(inc);
                        }
                        self.builder.position_at_end(inc);
                        let _ = self.builder.build_unconditional_branch(head);
                        self.builder.position_at_end(done);
                        self.set_array(slot, raw, cnt);
                        let _ = self.builder.build_unconditional_branch(m_bb);
                    }
                    self.builder.position_at_end(e_bb);
                    {
                        let msg = self.builder.build_global_string_ptr("Error: keys 参数必须是 dict\n", "kyse4").unwrap();
                        let _ = self.builder.build_call(self.printf, &[msg.as_pointer_value().into()], "kyse5");
                        let _ = self.builder.build_call(self.exit, &[self.ctx.i32_type().const_int(1, false).into()], "kyse6");
                        let _ = self.builder.build_unreachable();
                    }
                    self.builder.position_at_end(m_bb);
                } else if name == "split_str" && args.len() == 2 {
                    let sv = self.gen_expr(&args[0])?;
                    let sepv = self.gen_expr(&args[1])?;
                    let sp = self.load_p(sv);
                    let sep = self.load_p(sepv);
                    let i64ty = self.ctx.i64_type();
                    let zero = i64ty.const_int(0, false);
                    let one = i64ty.const_int(1, false);
                    let sl = self.builder.build_call(self.strlen, &[sp.into()], "sl").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                    let seplen = self.builder.build_call(self.strlen, &[sep.into()], "sl2").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                    let sz = self.xval_ty.size_of().unwrap();
                    let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                    let iv = self.alloc(i64ty, "spi");
                    let pv = self.alloc(i64ty, "spp");
                    let cv = self.alloc(i64ty, "spc");
                    let xv = self.alloc(i64ty, "spx");
                    let _ = self.builder.build_store(iv, zero);
                    let _ = self.builder.build_store(pv, zero);
                    let _ = self.builder.build_store(cv, zero);
                    let _ = self.builder.build_store(xv, zero);
                    let se0 = self.builder.build_int_compare(IntPredicate::EQ, seplen, zero, "se0").unwrap();
                    let s0_bb = self.ctx.append_basic_block(parent, "ss0");
                    let s1_bb = self.ctx.append_basic_block(parent, "ss1");
                    let m_bb = self.ctx.append_basic_block(parent, "ssm");
                    let _ = self.builder.build_conditional_branch(se0, s0_bb, s1_bb);
                    // --- s0_bb: sep=="" -> single [sp]
                    self.builder.position_at_end(s0_bb);
                    let b0 = self.builder.build_call(self.malloc, &[sz.into()], "b0").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let a0 = self.builder.build_pointer_cast(b0, self.xval_ptr(), "a0").unwrap();
                    let el0 = unsafe { self.builder.build_gep(self.xval_ty, a0, &[zero], "el0") }.unwrap();
                    let _ = self.builder.build_store(self.gep(el0, 0), self.ctx.i32_type().const_int(T_STR as u64, false));
                    let _ = self.builder.build_store(self.gep(el0, 3), sp);
                    self.set_array(slot, b0, one);
                    let _ = self.builder.build_unconditional_branch(m_bb);
                    // --- s1_bb: scan count then fill
                    self.builder.position_at_end(s1_bb);
                    let scan_head = self.ctx.append_basic_block(parent, "sph");
                    let scan_done = self.ctx.append_basic_block(parent, "spd");
                    let scan_body = self.ctx.append_basic_block(parent, "spb");
                    let scan_found = self.ctx.append_basic_block(parent, "spf");
                    let scan_inc = self.ctx.append_basic_block(parent, "spi2");
                    let _ = self.builder.build_unconditional_branch(scan_head);
                    self.builder.position_at_end(scan_head);
                    let cur = self.builder.build_load(i64ty, iv, "cur").unwrap().into_int_value();
                    let end = self.builder.build_int_add(cur, seplen, "end").unwrap();
                    let gt = self.builder.build_int_compare(IntPredicate::SGT, end, sl, "gt").unwrap();
                    let _ = self.builder.build_conditional_branch(gt, scan_done, scan_body);
                    self.builder.position_at_end(scan_body);
                    let pi = unsafe { self.builder.build_gep(self.ctx.i8_type(), sp, &[cur], "pi") }.unwrap();
                    let cmp = self.builder.build_call(self.memcmp, &[pi.into(), sep.into(), seplen.into()], "cmp").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                    let eq = self.builder.build_int_compare(IntPredicate::EQ, cmp, self.ctx.i32_type().const_int(0, false), "eq").unwrap();
                    let _ = self.builder.build_conditional_branch(eq, scan_found, scan_inc);
                    self.builder.position_at_end(scan_found);
                    let c = self.builder.build_load(i64ty, cv, "c").unwrap().into_int_value();
                    let c1 = self.builder.build_int_add(c, one, "c1").unwrap();
                    let _ = self.builder.build_store(cv, c1);
                    let ni = self.builder.build_int_add(cur, seplen, "ni").unwrap();
                    let _ = self.builder.build_store(iv, ni);
                    let _ = self.builder.build_unconditional_branch(scan_head);
                    self.builder.position_at_end(scan_inc);
                    let ni2 = self.builder.build_int_add(cur, one, "ni2").unwrap();
                    let _ = self.builder.build_store(iv, ni2);
                    let _ = self.builder.build_unconditional_branch(scan_head);
                    self.builder.position_at_end(scan_done);
                    let cc = self.builder.build_load(i64ty, cv, "cc").unwrap().into_int_value();
                    let n = self.builder.build_int_add(cc, one, "n").unwrap();
                    let bytes = self.builder.build_int_mul(n, sz, "bytes").unwrap();
                    let buf = self.builder.build_call(self.malloc, &[bytes.into()], "buf").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let arrp = self.builder.build_pointer_cast(buf, self.xval_ptr(), "arrp").unwrap();
                    let _ = self.builder.build_store(iv, zero);
                    let _ = self.builder.build_store(pv, zero);
                    let _ = self.builder.build_store(xv, zero);
                    let fill_head = self.ctx.append_basic_block(parent, "fph");
                    let fill_last = self.ctx.append_basic_block(parent, "fpl");
                    let fill_body = self.ctx.append_basic_block(parent, "fpb");
                    let fill_found = self.ctx.append_basic_block(parent, "fpf");
                    let fill_inc = self.ctx.append_basic_block(parent, "fpi");
                    let _ = self.builder.build_unconditional_branch(fill_head);
                    self.builder.position_at_end(fill_head);
                    let cur2 = self.builder.build_load(i64ty, iv, "cur2").unwrap().into_int_value();
                    let end2 = self.builder.build_int_add(cur2, seplen, "end2").unwrap();
                    let gt2 = self.builder.build_int_compare(IntPredicate::SGT, end2, sl, "gt2").unwrap();
                    let _ = self.builder.build_conditional_branch(gt2, fill_last, fill_body);
                    self.builder.position_at_end(fill_last);
                    let prv = self.builder.build_load(i64ty, pv, "prv").unwrap().into_int_value();
                    let pprv = unsafe { self.builder.build_gep(self.ctx.i8_type(), sp, &[prv], "pprv") }.unwrap();
                    let sublen = self.builder.build_int_sub(sl, prv, "sublen").unwrap();
                    let s1 = self.builder.build_int_add(sublen, one, "s1").unwrap();
                    let subb = self.builder.build_call(self.malloc, &[s1.into()], "subb").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let _ = self.builder.build_call(self.memcpy, &[subb.into(), pprv.into(), sublen.into()], "mc");
                    let zend = unsafe { self.builder.build_gep(self.ctx.i8_type(), subb, &[sublen], "ze") }.unwrap();
                    let _ = self.builder.build_store(zend, self.ctx.i8_type().const_int(0, false));
                    let x = self.builder.build_load(i64ty, xv, "x").unwrap().into_int_value();
                    let el = unsafe { self.builder.build_gep(self.xval_ty, arrp, &[x], "el") }.unwrap();
                    let _ = self.builder.build_store(self.gep(el, 0), self.ctx.i32_type().const_int(T_STR as u64, false));
                    let _ = self.builder.build_store(self.gep(el, 3), subb);
                    let fin = self.builder.build_int_add(x, one, "fin").unwrap();
                    self.set_array(slot, buf, fin);
                    let _ = self.builder.build_unconditional_branch(m_bb);
                    self.builder.position_at_end(fill_body);
                    let cur3 = self.builder.build_load(i64ty, iv, "cur3").unwrap().into_int_value();
                    let pi2 = unsafe { self.builder.build_gep(self.ctx.i8_type(), sp, &[cur3], "pi2") }.unwrap();
                    let cmp2 = self.builder.build_call(self.memcmp, &[pi2.into(), sep.into(), seplen.into()], "cmp2").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                    let eq2 = self.builder.build_int_compare(IntPredicate::EQ, cmp2, self.ctx.i32_type().const_int(0, false), "eq2").unwrap();
                    let _ = self.builder.build_conditional_branch(eq2, fill_found, fill_inc);
                    self.builder.position_at_end(fill_found);
                    let prv2 = self.builder.build_load(i64ty, pv, "prv2").unwrap().into_int_value();
                    let pprv2 = unsafe { self.builder.build_gep(self.ctx.i8_type(), sp, &[prv2], "pp2") }.unwrap();
                    let sublen2 = self.builder.build_int_sub(cur3, prv2, "sl2").unwrap();
                    let s2 = self.builder.build_int_add(sublen2, one, "s2").unwrap();
                    let subb2 = self.builder.build_call(self.malloc, &[s2.into()], "sub2").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let _ = self.builder.build_call(self.memcpy, &[subb2.into(), pprv2.into(), sublen2.into()], "mc2");
                    let zend2 = unsafe { self.builder.build_gep(self.ctx.i8_type(), subb2, &[sublen2], "ze2") }.unwrap();
                    let _ = self.builder.build_store(zend2, self.ctx.i8_type().const_int(0, false));
                    let x2 = self.builder.build_load(i64ty, xv, "x2").unwrap().into_int_value();
                    let el2 = unsafe { self.builder.build_gep(self.xval_ty, arrp, &[x2], "el2") }.unwrap();
                    let _ = self.builder.build_store(self.gep(el2, 0), self.ctx.i32_type().const_int(T_STR as u64, false));
                    let _ = self.builder.build_store(self.gep(el2, 3), subb2);
                    let x3 = self.builder.build_int_add(x2, one, "x3").unwrap();
                    let _ = self.builder.build_store(xv, x3);
                    let ni3 = self.builder.build_int_add(cur3, seplen, "ni3").unwrap();
                    let _ = self.builder.build_store(pv, ni3);
                    let _ = self.builder.build_store(iv, ni3);
                    let _ = self.builder.build_unconditional_branch(fill_head);
                    self.builder.position_at_end(fill_inc);
                    let ni4 = self.builder.build_int_add(cur3, one, "ni4").unwrap();
                    let _ = self.builder.build_store(iv, ni4);
                    let _ = self.builder.build_unconditional_branch(fill_head);
                    self.builder.position_at_end(m_bb);
                } else {
                    let sym = self.mod_names.get(name).cloned().or_else(|| {
                        self.cur_mod.as_ref().and_then(|cm| self.mod_names.get(&format!("{}::{}", cm, name)).cloned())
                    });
                    if let Some(sym) = sym {
                        self.call_fn(slot, &sym, args)?;
                    } else {
                        // 生成器函数：不执行函数体，创建生成器对象（对标 make_generator）
                        if self.gens.contains_key(name) {
                            self.gen_generator_new(slot, name, args)?;
                        } else if let Some(fv) = self.fns.get(name).cloned() {
                            let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = Vec::new();
                            for a in args {
                                let av = self.gen_expr(a)?;
                                cargs.push(av.into());
                            }
                            let call = self.builder.build_call(fv, &cargs, "call").unwrap();
                            let rv = call.try_as_basic_value().unwrap_basic().into_pointer_value();
                            self.copy(slot, rv);
                        } else {
                            // 一级函数值：被调者是变量（参数/let），槽里持有闭包对象 → 间接调用
                            let fslot = self.vars.get(name).cloned()
                                .or_else(|| self.mod_globals.get(name).map(|gv| gv.as_pointer_value()))
                                .ok_or_else(|| format!("函数不存在: {}", name))?;
                            self.gen_closure_call(slot, fslot, args)?;
                        }
                    }
                }
            }
            Expr::Array(elems, _) => {
                let n = self.ctx.i64_type().const_int(elems.len() as u64, false);
                let sz = self.xval_ty.size_of().unwrap();
                let total = self.builder.build_int_mul(n, sz, "tot").unwrap();
                let raw = self.builder.build_call(self.malloc, &[total.into()], "al").unwrap();
                let rawp = raw.try_as_basic_value().unwrap_basic().into_pointer_value();
                let arrp = self.builder.build_pointer_cast(rawp, self.xval_ptr(), "ap").unwrap();
                for (i, e) in elems.iter().enumerate() {
                    let v = self.gen_expr(e)?;
                    let ii = self.ctx.i64_type().const_int(i as u64, false);
                    let el = unsafe { self.builder.build_gep(self.xval_ty, arrp, &[ii], "el") }.unwrap();
                    self.copy(el, v);
                }
                self.set_array(slot, rawp, n);
            }
            Expr::Index(a, i, _) => {
                let av = self.gen_expr(a)?;
                let iv = self.gen_expr(i)?;
                let at = self.tag(av);
                let is_dict = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_DICT as u64, false), "igd").unwrap();
                let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let d_bb = self.ctx.append_basic_block(parent, "igd2");
                let a_bb = self.ctx.append_basic_block(parent, "iga");
                let merge = self.ctx.append_basic_block(parent, "igm");
                let _ = self.builder.build_conditional_branch(is_dict, d_bb, a_bb);
                self.builder.position_at_end(d_bb);
                {
                    let d = self.load_p(av);
                    let k = self.load_p(iv);
                    let vp = self.dict_find(d, k);
                    let isn = self.builder.build_is_null(vp, "ifn").unwrap();
                    let f_bb = self.ctx.append_basic_block(parent, "igf");
                    let n_bb = self.ctx.append_basic_block(parent, "ign");
                    let m2 = self.ctx.append_basic_block(parent, "igm2");
                    let _ = self.builder.build_conditional_branch(isn, f_bb, n_bb);
                    self.builder.position_at_end(f_bb);
                    {
                        // 缺键：报错退出（对标解释器 panic "字典没有键 k"）
                        let msg = self.builder.build_global_string_ptr("Error: 字典没有键 %s\n", "ignk").unwrap();
                        let _ = self.builder.build_call(self.printf, &[msg.as_pointer_value().into(), k.into()], "ignk2");
                        let _ = self.builder.build_call(self.exit, &[self.ctx.i32_type().const_int(1, false).into()], "ignk3");
                        let _ = self.builder.build_unreachable();
                    }
                    self.builder.position_at_end(n_bb);
                    {
                        self.copy(slot, vp);
                        let _ = self.builder.build_unconditional_branch(m2);
                    }
                    self.builder.position_at_end(m2);
                    let _ = self.builder.build_unconditional_branch(merge);
                }
                self.builder.position_at_end(a_bb);
                {
                    let ap = self.load_p(av);
                    let arrp = self.builder.build_pointer_cast(ap, self.xval_ptr(), "ap").unwrap();
                    let ii = self.load_i(iv);
                    let el = unsafe { self.builder.build_gep(self.xval_ty, arrp, &[ii], "el") }.unwrap();
                    self.copy(slot, el);
                    let _ = self.builder.build_unconditional_branch(merge);
                }
                self.builder.position_at_end(merge);
            }
            Expr::IndexAssign(a, i, v, _) => {
                // 目标容器按指针解析（不做值拷贝）：Ident → 变量槽；嵌套 Index → 父容器内条目地址。
                // copy() 已是容器深拷贝，若仍走 gen_expr 会写入临时副本导致赋值丢失。
                let target = self.resolve_container_ptr(a)?;
                let iv = self.gen_expr(i)?;
                let vv = self.gen_expr(v)?;
                let at = self.tag(target);
                let is_dict = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_DICT as u64, false), "iad").unwrap();
                let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let d_bb = self.ctx.append_basic_block(parent, "iad");
                let a_bb = self.ctx.append_basic_block(parent, "iaa");
                let merge = self.ctx.append_basic_block(parent, "iam");
                let _ = self.builder.build_conditional_branch(is_dict, d_bb, a_bb);
                self.builder.position_at_end(d_bb);
                {
                    let d = self.load_p(target);
                    let k = self.load_p(iv);
                    let vp = self.dict_find(d, k);
                    let isn = self.builder.build_is_null(vp, "dfn").unwrap();
                    let f_bb = self.ctx.append_basic_block(parent, "idf");
                    let n_bb = self.ctx.append_basic_block(parent, "idn");
                    let m2 = self.ctx.append_basic_block(parent, "idm");
                    let _ = self.builder.build_conditional_branch(isn, f_bb, n_bb);
                    self.builder.position_at_end(f_bb);
                    {
                        // 未找到：count<cap 则追加
                        let db = self.builder.build_pointer_cast(d, self.ctx.i64_type().ptr_type(inkwell::AddressSpace::from(0)), "dc").unwrap();
                        let cnt = self.builder.build_load(self.ctx.i64_type(), db, "dcnt").unwrap().into_int_value();
                        let capv = unsafe { self.builder.build_gep(self.ctx.i64_type(), db, &[self.ctx.i64_type().const_int(1, false)], "dcap") }.unwrap();
                        let cap = self.builder.build_load(self.ctx.i64_type(), capv, "dcapv").unwrap().into_int_value();
                        let full = self.builder.build_int_compare(IntPredicate::SGE, cnt, cap, "dfull").unwrap();
                        let ok_bb = self.ctx.append_basic_block(parent, "idok");
                        let no_bb = self.ctx.append_basic_block(parent, "idno");
                        let m3 = self.ctx.append_basic_block(parent, "idm3");
                        let _ = self.builder.build_conditional_branch(full, no_bb, ok_bb);
                        self.builder.position_at_end(ok_bb);
                        {
                            let slots = unsafe { self.builder.build_gep(self.ctx.i8_type(), d, &[self.ctx.i64_type().const_int(16, false)], "dsp") }.unwrap();
                            let off = self.builder.build_int_mul(cnt, self.ctx.i64_type().const_int(40, false), "dof").unwrap();
                            let slotp = unsafe { self.builder.build_gep(self.ctx.i8_type(), slots, &[off], "dsp2") }.unwrap();
                            let _ = self.builder.build_store(self.builder.build_pointer_cast(slotp, self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).ptr_type(inkwell::AddressSpace::from(0)), "kp").unwrap(), k);
                            let valp = unsafe { self.builder.build_gep(self.ctx.i8_type(), slotp, &[self.ctx.i64_type().const_int(8, false)], "dvp") }.unwrap();
                            let valx = self.builder.build_pointer_cast(valp, self.xval_ptr(), "dvx").unwrap();
                            self.copy(valx, vv);
                            self.copy(slot, valx);
                            let c1 = self.builder.build_int_add(cnt, self.ctx.i64_type().const_int(1, false), "dc1").unwrap();
                            let _ = self.builder.build_store(db, c1);
                            let _ = self.builder.build_unconditional_branch(m3);
                        }
                        self.builder.position_at_end(no_bb);
                        {
                            // 扩容：new_cap = cap*2，分配新 buffer，复制 count 个槽，再追加新键。
                            let newcap = self.builder.build_int_mul(cap, self.ctx.i64_type().const_int(2, false), "dcap2").unwrap();
                            let sz = self.builder.build_int_mul(self.ctx.i64_type().const_int(40, false), newcap, "dsz2").unwrap();
                            let newbytes = self.builder.build_int_add(self.ctx.i64_type().const_int(16, false), sz, "dnb2").unwrap();
                            let newbuf = self.builder.build_call(self.malloc, &[newbytes.into()], "dd2").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                            let ndb = self.builder.build_pointer_cast(newbuf, self.ctx.i64_type().ptr_type(inkwell::AddressSpace::from(0)), "ndc").unwrap();
                            let _ = self.builder.build_store(ndb, cnt);
                            let ncapv = unsafe { self.builder.build_gep(self.ctx.i64_type(), ndb, &[self.ctx.i64_type().const_int(1, false)], "ndcap") }.unwrap();
                            let _ = self.builder.build_store(ncapv, newcap);
                            let oldslots = unsafe { self.builder.build_gep(self.ctx.i8_type(), d, &[self.ctx.i64_type().const_int(16, false)], "odsp") }.unwrap();
                            let newslots = unsafe { self.builder.build_gep(self.ctx.i8_type(), newbuf, &[self.ctx.i64_type().const_int(16, false)], "ndsp") }.unwrap();
                            let copysz = self.builder.build_int_mul(cnt, self.ctx.i64_type().const_int(40, false), "dcpsz").unwrap();
                            let _ = self.builder.build_call(self.memcpy, &[newslots.into(), oldslots.into(), copysz.into()], "mcpy");

                            let off = self.builder.build_int_mul(cnt, self.ctx.i64_type().const_int(40, false), "dof2").unwrap();
                            let slotp = unsafe { self.builder.build_gep(self.ctx.i8_type(), newslots, &[off], "dsp3") }.unwrap();
                            let _ = self.builder.build_store(self.builder.build_pointer_cast(slotp, self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).ptr_type(inkwell::AddressSpace::from(0)), "kp2").unwrap(), k);
                            let valp = unsafe { self.builder.build_gep(self.ctx.i8_type(), slotp, &[self.ctx.i64_type().const_int(8, false)], "dvp2") }.unwrap();
                            let valx = self.builder.build_pointer_cast(valp, self.xval_ptr(), "dvx2").unwrap();
                            self.copy(valx, vv);
                            self.copy(slot, valx);
                            let c2 = self.builder.build_int_add(cnt, self.ctx.i64_type().const_int(1, false), "dc2").unwrap();
                            let _ = self.builder.build_store(ndb, c2);
                            self.set_dict(target, newbuf);
                            let _ = self.builder.build_unconditional_branch(m3);
                        }
                        self.builder.position_at_end(m3);
                        let _ = self.builder.build_unconditional_branch(m2);
                    }
                    self.builder.position_at_end(n_bb);
                    {
                        self.copy(vp, vv);
                        self.copy(slot, vp);
                        let _ = self.builder.build_unconditional_branch(m2);
                    }
                    self.builder.position_at_end(m2);
                    let _ = self.builder.build_unconditional_branch(merge);
                }
                self.builder.position_at_end(a_bb);
                {
                    let ap = self.load_p(target);
                    let arrp = self.builder.build_pointer_cast(ap, self.xval_ptr(), "ap").unwrap();
                    let ii = self.load_i(iv);
                    let el = unsafe { self.builder.build_gep(self.xval_ty, arrp, &[ii], "el") }.unwrap();
                    self.copy(el, vv);
                    self.copy(slot, el);
                    let _ = self.builder.build_unconditional_branch(merge);
                }
                self.builder.position_at_end(merge);
            }
            Expr::Dict(pairs, _) => {
                let n = pairs.len() as u64;
                let cap = if n < 4 { 4u64 } else { n * 2 };
                let bytes = self.builder.build_int_add(self.ctx.i64_type().const_int(16, false), self.ctx.i64_type().const_int(40 * cap, false), "db").unwrap();
                let buf = self.builder.build_call(self.malloc, &[bytes.into()], "dd").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let db = self.builder.build_pointer_cast(buf, self.ctx.i64_type().ptr_type(inkwell::AddressSpace::from(0)), "dc").unwrap();
                let _ = self.builder.build_store(db, self.ctx.i64_type().const_int(0, false));
                let capv = unsafe { self.builder.build_gep(self.ctx.i64_type(), db, &[self.ctx.i64_type().const_int(1, false)], "dcap") }.unwrap();
                let _ = self.builder.build_store(capv, self.ctx.i64_type().const_int(cap, false));
                let slots = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[self.ctx.i64_type().const_int(16, false)], "dsp") }.unwrap();
                for (i, (k, e)) in pairs.iter().enumerate() {
                    let kv = self.gen_expr(e)?;
                    let off = self.ctx.i64_type().const_int((i as u64) * 40, false);
                    let slotp = unsafe { self.builder.build_gep(self.ctx.i8_type(), slots, &[off], "dsp2") }.unwrap();
                    let kg = self.builder.build_global_string_ptr(k, "dk").unwrap();
                    let _ = self.builder.build_store(self.builder.build_pointer_cast(slotp, self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).ptr_type(inkwell::AddressSpace::from(0)), "kp").unwrap(), kg.as_pointer_value());
                    let valp = unsafe { self.builder.build_gep(self.ctx.i8_type(), slotp, &[self.ctx.i64_type().const_int(8, false)], "dvp") }.unwrap();
                    let valx = self.builder.build_pointer_cast(valp, self.xval_ptr(), "dvx").unwrap();
                    self.copy(valx, kv);
                    let _ = self.builder.build_store(db, self.ctx.i64_type().const_int((i as u64) + 1, false));
                }
                self.set_dict(slot, buf);
            }
            Expr::Lambda(func, _) => {
                // 收集自由变量（body 中引用、当前 vars 存在、不在参数 → 捕获为额外参数）
                let mut capts: Vec<(String, PointerValue<'ctx>)> = Vec::new();
                let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
                for p in &func.params { seen.insert(p.clone()); }
                self.collect_free_vars(&func.body, &seen, &mut capts);
                // gen_function 会 clear vars；收集完自由变量后保存外层变量表，生成 lambda 后恢复
                let saved_vars = std::mem::take(&mut self.vars);
                let sym = format!("__lambda{}", self.lambda_count);
                self.lambda_count += 1;
                let mut params2 = func.params.clone();
                for (n, _) in &capts { params2.push(n.clone()); }
                let argtys = params2.iter().map(|_| self.xval_ptr().into()).collect::<Vec<inkwell::types::BasicMetadataTypeEnum>>();
                let ft = self.xval_ptr().fn_type(&argtys, false);
                let fv = self.module.add_function(&sym, ft, None);
                self.fns.insert(sym.clone(), fv);
                let main_pos = self.builder.get_insert_block().unwrap();
                let lr = self.gen_function(&sym, &params2, &func.body);
                // 恢复外层变量表（无论成功与否），避免污染父函数后续语句
                self.vars = saved_vars;
                // 无论成功与否都恢复插入位置，避免错误路径污染父函数
                self.builder.position_at_end(main_pos);
                self.last_lambda = Some((fv, capts.clone()));
                if let Err(e) = lr { return Err(e); }
                // 一级函数值：生成运行时闭包对象（fnptr=派发 thunk），指针存 slot[1]
                // （对标解释器把函数当 Value 传递；compose/curry 等高阶场景靠它间接调用）
                let th = self.ensure_lambda_thunk(fv, func.params.len(), capts.len());
                self.store_closure_obj(slot, th.as_global_value().as_pointer_value(), func.params.len() as u64, &capts);
            }
            Expr::Match(subj, arms, _) => {
                let sv = self.gen_expr(subj)?;
                self.set_int(slot, 0);
                let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let merge = self.ctx.append_basic_block(parent, "mmerge");
                let n = arms.len();
                let mut i = 0;
                while i < n {
                    let (pat, e) = &arms[i];
                    let then_bb = self.ctx.append_basic_block(parent, "mthen");
                    let next_bb = if i + 1 < n { self.ctx.append_basic_block(parent, "mnext") } else { merge };
                    let cond = match pat {
                        MatchPat::Lit(v) => self.pat_lit_eq(sv, v),
                        MatchPat::Wildcard => self.ctx.bool_type().const_int(1, false),
                        MatchPat::Range(lo, hi) => self.pat_range(sv, *lo, *hi),
                        MatchPat::Dict(fields) => self.pat_dict_match(sv, fields)?,
                    };
                    let _ = self.builder.build_conditional_branch(cond, then_bb, next_bb);
                    self.builder.position_at_end(then_bb);
                    let rv = self.gen_expr(e)?;
                    self.copy(slot, rv);
                    let _ = self.builder.build_unconditional_branch(merge);
                    self.builder.position_at_end(next_bb);
                    i += 1;
                }
                self.builder.position_at_end(merge);
            }
            Expr::Range(lo, hi, _) => {
                let lv = self.gen_expr(lo)?;
                let hv = self.gen_expr(hi)?;
                let buf = self.builder.build_call(self.malloc, &[self.ctx.i64_type().const_int(16, false).into()], "rb").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let rb = self.builder.build_pointer_cast(buf, self.ctx.i64_type().ptr_type(inkwell::AddressSpace::from(0)), "rc").unwrap();
                let li = self.to_i64(lv);
                let hi2 = self.to_i64(hv);
                let _ = self.builder.build_store(rb, li);
                let hi_p = unsafe { self.builder.build_gep(self.ctx.i64_type(), rb, &[self.ctx.i64_type().const_int(1, false)], "rh") }.unwrap();
                let _ = self.builder.build_store(hi_p, hi2);
                self.set_range(slot, buf);
            }
            Expr::Move(id, _) => {
                let name = interner().lookup(*id);
                let target = self.vars.get(&name).cloned().ok_or_else(|| format!("变量未定义: {}", name))?;
                self.copy(slot, target);
                self.set_int(target, 0);
            }
            Expr::AddrOf(inner, _) | Expr::RawAddr(inner, _) | Expr::AddrOfMut(inner, _) => {
                let name = match inner.as_ref() {
                    Expr::Ident(iid, _) => interner().lookup(*iid),
                    _ => return Err("取地址仅支持变量".to_string()),
                };
                let target = self.vars.get(&name).cloned().ok_or_else(|| format!("变量未定义: {}", name))?;
                let pv = self.builder.build_ptr_to_int(target, self.ctx.i64_type(), "addr").unwrap();
                self.set_ptr(slot, pv);
            }
            Expr::Deref(inner, _) => {
                let v = self.gen_expr(inner)?;
                let p = self.load_i(v);
                let pp = self.builder.build_int_to_ptr(p, self.xval_ptr(), "dref").unwrap();
                self.copy(slot, pp);
            }
            Expr::DerefAssign(inner, val, _) => {
                let v = self.gen_expr(inner)?;
                let p = self.load_i(v);
                let pp = self.builder.build_int_to_ptr(p, self.xval_ptr(), "dref").unwrap();
                let vv = self.gen_expr(val)?;
                self.copy(pp, vv);
                self.copy(slot, pp);
            }
            Expr::WeakRef(inner, _) => {
                let name = match inner.as_ref() {
                    Expr::Ident(iid, _) => interner().lookup(*iid),
                    Expr::AddrOf(i2, _) | Expr::AddrOfMut(i2, _) => match i2.as_ref() {
                        Expr::Ident(iid, _) => interner().lookup(*iid),
                        _ => return Err("weak 仅支持变量".to_string()),
                    },
                    _ => return Err("weak 仅支持变量".to_string()),
                };
                let target = self.vars.get(&name).cloned().ok_or_else(|| format!("变量未定义: {}", name))?;
                let pv = self.builder.build_ptr_to_int(target, self.ctx.i64_type(), "wk").unwrap();
                self.set_ptr(slot, pv);
            }
            Expr::PrivateMember(obj, fname_id, _) => {
                let cname = self.expr_class(obj)?;
                let ci = self.classes.get(&cname).cloned().ok_or_else(|| format!("未知类 {}", cname))?;
                let fname = interner().lookup(*fname_id);
                let idx = ci.fields.iter().position(|f| f == &fname).ok_or_else(|| format!("类 {} 无字段 {}", cname, fname))? as u64;
                let objv = self.gen_expr(obj)?;
                let arr = self.load_p(objv);
                let el = unsafe { self.builder.build_gep(self.xval_ty, arr, &[self.ctx.i64_type().const_int(idx, false)], "m") }.unwrap();
                self.copy(slot, el);
            }
            Expr::PrivateMemberAssign(obj, fname_id, val, _) => {
                let cname = self.expr_class(obj)?;
                let ci = self.classes.get(&cname).cloned().ok_or_else(|| format!("未知类 {}", cname))?;
                let fname = interner().lookup(*fname_id);
                let idx = ci.fields.iter().position(|f| f == &fname).ok_or_else(|| format!("类 {} 无字段 {}", cname, fname))? as u64;
                let objv = self.gen_expr(obj)?;
                let arr = self.load_p(objv);
                let el = unsafe { self.builder.build_gep(self.xval_ty, arr, &[self.ctx.i64_type().const_int(idx, false)], "m") }.unwrap();
                let v = self.gen_expr(val)?;
                self.copy(el, v);
                self.copy(slot, el);
            }
            Expr::Anchor(inner, _, _) => {
                // 潮汐锚定：codegen 侧无注册表，透明求值内层表达式
                let v = self.gen_expr(inner)?;
                self.copy(slot, v);
            }
            _ => {
                return Err(format!("LLVM 后端暂不支持该表达式: {:?}", e));
            }
        }
        Ok(())
    }

    fn gen_binop(&mut self, slot: PointerValue<'ctx>, a: &Expr, op: Op, b: &Expr) -> Result<(), String> {
        // null 字面量比较：codegen 无运行时 Null 值，按解释器语义折叠
        // （解释器中 null 是独立值：null==null 为 true，其余任何值 == null 均为 false）
        if matches!(op, Op::Equal | Op::Neq) {
            // 解析器对 null 产出 Ident("null")（对标解释器 7308 特判），兼识别 Expr::Null
            let isn = |e: &Expr| match e {
                Expr::Null(_) => true,
                Expr::Ident(i, _) => interner().lookup(*i) == "null",
                _ => false,
            };
            let an = isn(a);
            let bn = isn(b);
            if an || bn {
                let eq = an && bn;
                self.set_bool(slot, if matches!(op, Op::Equal) { eq } else { !eq });
                return Ok(());
            }
        }
        let av = self.gen_expr(a)?;
        let bv = self.gen_expr(b)?;
        let at = self.tag(av);
        let bt = self.tag(bv);
        let af = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_FLOAT as u64, false), "af").unwrap();
        let bf = self.builder.build_int_compare(IntPredicate::EQ, bt, self.ctx.i32_type().const_int(T_FLOAT as u64, false), "bf").unwrap();
        let as_ = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_STR as u64, false), "as").unwrap();
        let bs_ = self.builder.build_int_compare(IntPredicate::EQ, bt, self.ctx.i32_type().const_int(T_STR as u64, false), "bs").unwrap();
        let aa = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_ARRAY as u64, false), "aa").unwrap();
        let ba = self.builder.build_int_compare(IntPredicate::EQ, bt, self.ctx.i32_type().const_int(T_ARRAY as u64, false), "ba").unwrap();
        let is_float = self.builder.build_or(af, bf, "orflt").unwrap();
        let is_str = self.builder.build_or(as_, bs_, "orstr").unwrap();
        let is_arr = self.builder.build_or(aa, ba, "orarr").unwrap();
        // alloca 必须在条件分支之前（分支后的块已有 terminator，不能插入指令）
        let result_slot = self.alloc(self.xval_ty, "bop");
        let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
        let s_bb = self.ctx.append_basic_block(parent, "sbop");
        let a_bb = self.ctx.append_basic_block(parent, "abop");
        let f_bb = self.ctx.append_basic_block(parent, "fop");
        let i_bb = self.ctx.append_basic_block(parent, "iop");
        let t1 = self.ctx.append_basic_block(parent, "t1");
        let t2 = self.ctx.append_basic_block(parent, "t2");
        let merge = self.ctx.append_basic_block(parent, "bmerge");
        let _ = self.builder.build_conditional_branch(is_str, s_bb, t1);
        self.builder.position_at_end(t1);
        let _ = self.builder.build_conditional_branch(is_arr, a_bb, t2);
        self.builder.position_at_end(t2);
        let _ = self.builder.build_conditional_branch(is_float, f_bb, i_bb);
        self.builder.position_at_end(s_bb);
        self.str_op(result_slot, av, bv, op.clone());
        let _ = self.builder.build_unconditional_branch(merge);
        self.builder.position_at_end(a_bb);
        self.arr_op(result_slot, av, bv, op.clone());
        let _ = self.builder.build_unconditional_branch(merge);
        self.builder.position_at_end(i_bb);
        self.int_op(result_slot, av, bv, op.clone());
        let _ = self.builder.build_unconditional_branch(merge);
        self.builder.position_at_end(f_bb);
        self.float_op(result_slot, av, bv, op);
        let _ = self.builder.build_unconditional_branch(merge);
        self.builder.position_at_end(merge);
        self.copy(slot, result_slot);
        Ok(())
    }

    // 运行时把任意标量值转成 C 字符串指针（对标解释器 to_str：bool/float/int/str，其余 "(x)"）
    // 用于 str_op：字符串与非字符串（如 int）相加时先转换，否则 strlen 读到 int 的 i64 字段当指针 → 访问违例
    fn coerce_str_ptr(&mut self, v: PointerValue<'ctx>) -> PointerValue<'ctx> {
        let i64t = self.ctx.i64_type();
        let at = self.tag(v);
        let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
        let bb = self.ctx.append_basic_block(parent, "csbb");
        let chk_f = self.ctx.append_basic_block(parent, "csf");
        let fb = self.ctx.append_basic_block(parent, "csfb");
        let chk_i = self.ctx.append_basic_block(parent, "csi");
        let ib = self.ctx.append_basic_block(parent, "csib");
        let sb = self.ctx.append_basic_block(parent, "cssb");
        let ob = self.ctx.append_basic_block(parent, "csob");
        let mg = self.ctx.append_basic_block(parent, "csm");
        let is_b = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_BOOL as u64, false), "csbt").unwrap();
        let _ = self.builder.build_conditional_branch(is_b, bb, chk_f);
        self.builder.position_at_end(bb);
        let p_b = {
            let iv = self.load_i(v);
            let is_true = self.builder.build_int_compare(IntPredicate::NE, iv, i64t.const_int(0, false), "csbt2").unwrap();
            let ts = self.builder.build_global_string_ptr("true", "cst").unwrap();
            let fs = self.builder.build_global_string_ptr("false", "csf2").unwrap();
            self.builder.build_select(is_true, ts.as_pointer_value(), fs.as_pointer_value(), "cssp").unwrap().into_pointer_value()
        };
        let _ = self.builder.build_unconditional_branch(mg);
        self.builder.position_at_end(chk_f);
        let is_f = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_FLOAT as u64, false), "csft").unwrap();
        let _ = self.builder.build_conditional_branch(is_f, fb, chk_i);
        self.builder.position_at_end(fb);
        let p_f = {
            let fv0 = self.load_f(v);
            self.builder.build_call(self.xdtoa, &[fv0.into()], "csftos").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value()
        };
        let _ = self.builder.build_unconditional_branch(mg);
        self.builder.position_at_end(chk_i);
        let is_i = self.builder.build_or(
            self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_INT as u64, false), "csit").unwrap(),
            self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_INT64 as u64, false), "csit64").unwrap(),
            "csiior").unwrap();
        let _ = self.builder.build_conditional_branch(is_i, ib, sb);
        self.builder.position_at_end(ib);
        let p_i = {
            let iv = self.load_i(v);
            let buf = self.builder.build_call(self.malloc, &[i64t.const_int(64, false).into()], "csib2").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
            let fi = self.builder.build_global_string_ptr("%lld", "csfg").unwrap();
            let _ = self.builder.build_call(self.snprintf, &[buf.into(), i64t.const_int(64, false).into(), fi.as_pointer_value().into(), iv.into()], "csi2s");
            buf
        };
        let _ = self.builder.build_unconditional_branch(mg);
        self.builder.position_at_end(sb);
        let p_s = self.load_p(v);
        let _ = self.builder.build_unconditional_branch(mg);
        self.builder.position_at_end(ob);
        let p_o = self.builder.build_global_string_ptr("(x)", "csox").unwrap().as_pointer_value();
        let _ = self.builder.build_unconditional_branch(mg);
        self.builder.position_at_end(mg);
        let r = self.builder.build_phi(self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), "csphi").unwrap();
        r.add_incoming(&[(&p_b, bb), (&p_f, fb), (&p_i, ib), (&p_s, sb), (&p_o, ob)]);
        r.as_basic_value().into_pointer_value()
    }

    fn str_op(&mut self, slot: PointerValue<'ctx>, a: PointerValue<'ctx>, b: PointerValue<'ctx>, op: Op) {
        let p1 = self.coerce_str_ptr(a);
        let p2 = self.coerce_str_ptr(b);
        let i8ty = self.ctx.i8_type();
        match op {
            Op::Add => {
                let l1 = self.builder.build_call(self.strlen, &[p1.into()], "l1").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let l2 = self.builder.build_call(self.strlen, &[p2.into()], "l2").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let total = self.builder.build_int_add(l1, l2, "tot").unwrap();
                let total1 = self.builder.build_int_add(total, self.ctx.i64_type().const_int(1, false), "tot1").unwrap();
                let buf = self.builder.build_call(self.malloc, &[total1.into()], "sb").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let _ = self.builder.build_call(self.memcpy, &[buf.into(), p1.into(), l1.into()], "mc1");
                let b2 = unsafe { self.builder.build_gep(i8ty, buf, &[l1], "b2") }.unwrap();
                let _ = self.builder.build_call(self.memcpy, &[b2.into(), p2.into(), l2.into()], "mc2");
                let end = unsafe { self.builder.build_gep(i8ty, buf, &[total], "end") }.unwrap();
                let _ = self.builder.build_store(end, i8ty.const_int(0, false));
                let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_STR as u64, false));
                let _ = self.builder.build_store(self.gep(slot, 3), buf);
            }
            Op::Equal => {
                let r = self.builder.build_call(self.strcmp, &[p1.into(), p2.into()], "sc").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let z = self.builder.build_int_compare(IntPredicate::EQ, r, self.ctx.i32_type().const_int(0, false), "eq").unwrap();
                self.set_bool(slot, false);
                let _ = self.builder.build_store(self.gep(slot, 1), self.builder.build_int_z_extend(z, self.ctx.i64_type(), "z").unwrap());
            }
            Op::Neq => {
                let r = self.builder.build_call(self.strcmp, &[p1.into(), p2.into()], "sc").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let z = self.builder.build_int_compare(IntPredicate::NE, r, self.ctx.i32_type().const_int(0, false), "ne").unwrap();
                self.set_bool(slot, false);
                let _ = self.builder.build_store(self.gep(slot, 1), self.builder.build_int_z_extend(z, self.ctx.i64_type(), "z").unwrap());
            }
            _ => { self.set_int(slot, 0); }
        }
    }

    fn arr_op(&mut self, slot: PointerValue<'ctx>, a: PointerValue<'ctx>, b: PointerValue<'ctx>, op: Op) {
        if !matches!(op, Op::Add) { self.set_int(slot, 0); return; }
        let na = self.load_i(a);
        let nb = self.load_i(b);
        let pa = self.load_p(a);
        let pb = self.load_p(b);
        let sz = self.xval_ty.size_of().unwrap();
        let total = self.builder.build_int_add(na, nb, "tot").unwrap();
        let bytes = self.builder.build_int_mul(total, sz, "bytes").unwrap();
        let buf = self.builder.build_call(self.malloc, &[bytes.into()], "ab").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let arrp = self.builder.build_pointer_cast(buf, self.xval_ptr(), "ap").unwrap();
        let aarrp = self.builder.build_pointer_cast(pa, self.xval_ptr(), "aap").unwrap();
        let abytes = self.builder.build_int_mul(na, sz, "ab").unwrap();
        let i8pt = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
        let arrp8 = self.builder.build_pointer_cast(arrp, i8pt, "a8").unwrap();
        let aarrp8 = self.builder.build_pointer_cast(aarrp, i8pt, "aa8").unwrap();
        let _ = self.builder.build_call(self.memcpy, &[arrp8.into(), aarrp8.into(), abytes.into()], "mc1");
        let off = unsafe { self.builder.build_gep(self.xval_ty, arrp, &[na], "off") }.unwrap();
        let barrp = self.builder.build_pointer_cast(pb, self.xval_ptr(), "bap").unwrap();
        let off8 = self.builder.build_pointer_cast(off, i8pt, "o8").unwrap();
        let barrp8 = self.builder.build_pointer_cast(barrp, i8pt, "ba8").unwrap();
        let bbytes = self.builder.build_int_mul(nb, sz, "bb").unwrap();
        let _ = self.builder.build_call(self.memcpy, &[off8.into(), barrp8.into(), bbytes.into()], "mc2");
        self.set_array(slot, buf, total);
    }

    fn int_op(&self, slot: PointerValue<'ctx>, a: PointerValue<'ctx>, b: PointerValue<'ctx>, op: Op) {
        let ai = self.load_i(a);
        let bi = self.load_i(b);
        let zext = |b: &Self, r: IntValue<'ctx>| b.builder.build_int_z_extend(r, b.ctx.i64_type(), "z").unwrap();
        // 对标解释器 Int(i32) 回绕：双操作数均为 32 位 int 时结果回绕 i32；
        // 任一为 Int64 标签则保持 64 位（store_int_result 运行时 select）
        let ta = self.tag(a);
        let tb = self.tag(b);
        let i32t = self.ctx.i32_type();
        let is64 = {
            let a64 = self.builder.build_int_compare(IntPredicate::EQ, ta, i32t.const_int(T_INT64 as u64, false), "ioa").unwrap();
            let b64 = self.builder.build_int_compare(IntPredicate::EQ, tb, i32t.const_int(T_INT64 as u64, false), "iob").unwrap();
            self.builder.build_or(a64, b64, "ioor").unwrap()
        };
        match op {
            Op::Add => { let r = self.builder.build_int_add(ai, bi, "add").unwrap(); self.store_int_result(slot, r, is64); }
            Op::Sub => { let r = self.builder.build_int_sub(ai, bi, "sub").unwrap(); self.store_int_result(slot, r, is64); }
            Op::Mul => { let r = self.builder.build_int_mul(ai, bi, "mul").unwrap(); self.store_int_result(slot, r, is64); }
            Op::Div => { let r = self.builder.build_int_signed_div(ai, bi, "div").unwrap(); self.store_int_result(slot, r, is64); }
            Op::Mod => { let r = self.builder.build_int_signed_rem(ai, bi, "mod").unwrap(); self.store_int_result(slot, r, is64); }
            Op::And => { let r = self.builder.build_and(ai, bi, "and").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), r); }
            Op::Or => { let r = self.builder.build_or(ai, bi, "or").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), r); }
            Op::BAnd => { let r = self.builder.build_and(ai, bi, "band").unwrap(); self.store_int_result(slot, r, is64); }
            Op::BOr => { let r = self.builder.build_or(ai, bi, "bor").unwrap(); self.store_int_result(slot, r, is64); }
            Op::BXor => { let r = self.builder.build_xor(ai, bi, "bxor").unwrap(); self.store_int_result(slot, r, is64); }
            Op::Shl | Op::Shr => {
                // 移位量 >=64 时 LLVM 视为未定义，先 &63 再 select 兜底（对标解释器：左移/逻辑越界→0，右移负数→-1）
                let i64t = self.ctx.i64_type();
                let c63 = i64t.const_int(63, false);
                let c64 = i64t.const_int(64, false);
                let zero = i64t.const_int(0, false);
                let amt = self.builder.build_and(bi, c63, "shlamt").unwrap();
                let overflow = self.builder.build_int_compare(IntPredicate::UGE, bi, c64, "shlovf").unwrap();
                if matches!(op, Op::Shl) {
                    let shifted = self.builder.build_left_shift(ai, amt, "shl").unwrap();
                    let r = self.builder.build_select(overflow, zero, shifted, "shlr").unwrap().into_int_value();
                    self.store_int_result(slot, r, is64);
                } else {
                    let neg = self.builder.build_int_compare(IntPredicate::SLT, ai, zero, "shrneg").unwrap();
                    let m1 = i64t.const_int(-1i64 as u64, true);
                    let fill = self.builder.build_select(neg, m1, zero, "shrfill").unwrap().into_int_value();
                    let shifted = self.builder.build_right_shift(ai, amt, true, "ashr").unwrap();
                    let r = self.builder.build_select(overflow, fill, shifted, "shrr").unwrap().into_int_value();
                    self.store_int_result(slot, r, is64);
                }
            }
            Op::Gt => { let r = self.builder.build_int_compare(IntPredicate::SGT, ai, bi, "gt").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), zext(self, r)); }
            Op::Lt => { let r = self.builder.build_int_compare(IntPredicate::SLT, ai, bi, "lt").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), zext(self, r)); }
            Op::Le => { let r = self.builder.build_int_compare(IntPredicate::SLE, ai, bi, "le").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), zext(self, r)); }
            Op::Ge => { let r = self.builder.build_int_compare(IntPredicate::SGE, ai, bi, "ge").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), zext(self, r)); }
            Op::Equal => { let r = self.builder.build_int_compare(IntPredicate::EQ, ai, bi, "eq").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), zext(self, r)); }
            Op::Neq | Op::RelCmp => { let r = self.builder.build_int_compare(IntPredicate::NE, ai, bi, "ne").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), zext(self, r)); }
        }
    }
    fn float_op(&self, slot: PointerValue<'ctx>, a: PointerValue<'ctx>, b: PointerValue<'ctx>, op: Op) {
        let af = self.to_f64(a);
        let bf = self.to_f64(b);
        let zext = |b: &Self, r: IntValue<'ctx>| b.builder.build_int_z_extend(r, b.ctx.i64_type(), "z").unwrap();
        match op {
            Op::Add => { let r = self.builder.build_float_add(af, bf, "add").unwrap(); self.set_float(slot, 0.0); let _ = self.builder.build_store(self.gep(slot,2), r); }
            Op::Sub => { let r = self.builder.build_float_sub(af, bf, "sub").unwrap(); self.set_float(slot, 0.0); let _ = self.builder.build_store(self.gep(slot,2), r); }
            Op::Mul => { let r = self.builder.build_float_mul(af, bf, "mul").unwrap(); self.set_float(slot, 0.0); let _ = self.builder.build_store(self.gep(slot,2), r); }
            Op::Div => { let r = self.builder.build_float_div(af, bf, "div").unwrap(); self.set_float(slot, 0.0); let _ = self.builder.build_store(self.gep(slot,2), r); }
            Op::Mod => {
                let r = self.builder.build_float_rem(af, bf, "mod").unwrap();
                self.set_float(slot, 0.0);
                let _ = self.builder.build_store(self.gep(slot, 2), r);
            }
            Op::And | Op::Or => { self.set_bool(slot, false); }
            // 浮点不支持位运算（解释器侧报运行时错），codegen 侧兜底为 0
            Op::BAnd | Op::BOr | Op::BXor | Op::Shl | Op::Shr => { self.set_int(slot, 0); }
            Op::Gt => { let r = self.builder.build_float_compare(FloatPredicate::OGT, af, bf, "gt").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), zext(self, r)); }
            Op::Lt => { let r = self.builder.build_float_compare(FloatPredicate::OLT, af, bf, "lt").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), zext(self, r)); }
            Op::Le => { let r = self.builder.build_float_compare(FloatPredicate::OLE, af, bf, "le").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), zext(self, r)); }
            Op::Ge => { let r = self.builder.build_float_compare(FloatPredicate::OGE, af, bf, "ge").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), zext(self, r)); }
            Op::Equal => { let r = self.builder.build_float_compare(FloatPredicate::OEQ, af, bf, "eq").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), zext(self, r)); }
            Op::Neq | Op::RelCmp => { let r = self.builder.build_float_compare(FloatPredicate::ONE, af, bf, "ne").unwrap(); self.set_bool(slot, false); let _ = self.builder.build_store(self.gep(slot,1), zext(self, r)); }
        }
    }

    fn neg(&self, v: PointerValue<'ctx>) -> PointerValue<'ctx> {
        let tag = self.tag(v);
        let is_f = self.builder.build_int_compare(IntPredicate::EQ, tag, self.ctx.i32_type().const_int(T_FLOAT as u64, false), "isf").unwrap();
        let res = self.alloc(self.xval_ty, "neg");
        let f_bb = self.ctx.append_basic_block(self.builder.get_insert_block().unwrap().get_parent().unwrap(), "nf");
        let i_bb = self.ctx.append_basic_block(self.builder.get_insert_block().unwrap().get_parent().unwrap(), "ni");
        let m = self.ctx.append_basic_block(self.builder.get_insert_block().unwrap().get_parent().unwrap(), "nm");
        let _ = self.builder.build_conditional_branch(is_f, f_bb, i_bb);
        self.builder.position_at_end(i_bb);
        let iv = self.load_i(v);
        let neg = self.builder.build_int_sub(self.ctx.i64_type().const_int(0, false), iv, "ni").unwrap();
        let _ = self.builder.build_store(self.gep(res,0), self.ctx.i32_type().const_int(T_INT as u64, false));
        let _ = self.builder.build_store(self.gep(res,1), neg);
        let _ = self.builder.build_unconditional_branch(m);
        self.builder.position_at_end(f_bb);
        let fv = self.load_f(v);
        let nf = self.builder.build_float_sub(self.ctx.f64_type().const_float(0.0), fv, "nf").unwrap();
        let _ = self.builder.build_store(self.gep(res,0), self.ctx.i32_type().const_int(T_FLOAT as u64, false));
        let _ = self.builder.build_store(self.gep(res,2), nf);
        let _ = self.builder.build_unconditional_branch(m);
        self.builder.position_at_end(m);
        res
    }

    fn emit_value(&mut self, v: PointerValue<'ctx>) {
        let pf = self.ensure_print_val();
        let _ = self.builder.build_call(pf, &[v.into()], "pv");
    }

    // 生成（一次）递归值打印器：void __xprint_val(XValue* v)
    // 对标解释器 fmt_value：数组打印 [a, b, c]（修复此前无数组分支、掉进整数
    // 分支打出长度字段的问题），dict 打印 "(dict n=%lld)"，其余 str/float/bool/int
    fn ensure_print_val(&mut self) -> inkwell::values::FunctionValue<'ctx> {
        if let Some(f) = self.module.get_function("__xprint_val") { return f; }
        let cur_bb = self.builder.get_insert_block().unwrap();
        let f = self.module.add_function("__xprint_val", self.ctx.void_type().fn_type(&[self.xval_ptr().into()], false), None);
        let e = self.ctx.append_basic_block(f, "entry");
        self.builder.position_at_end(e);
        let v = f.get_nth_param(0).unwrap().into_pointer_value();
        let tag = self.tag(v);
        let fs = self.builder.build_global_string_ptr("%s", "fs").unwrap();
        let fl = self.builder.build_global_string_ptr("%lld", "fl").unwrap();
        let s_bb = self.ctx.append_basic_block(f, "ps");
        let arr_chk = self.ctx.append_basic_block(f, "pachk");
        let a_bb = self.ctx.append_basic_block(f, "pa");
        let a_cond = self.ctx.append_basic_block(f, "pac");
        let a_sepchk = self.ctx.append_basic_block(f, "pasc");
        let a_sep = self.ctx.append_basic_block(f, "pas");
        let a_el = self.ctx.append_basic_block(f, "pae");
        let a_tail = self.ctx.append_basic_block(f, "pat");
        let d_chk = self.ctx.append_basic_block(f, "pdchk");
        let d_bb = self.ctx.append_basic_block(f, "pd");
        let f_chk = self.ctx.append_basic_block(f, "pfchk");
        let f_bb = self.ctx.append_basic_block(f, "pf");
        let b_chk = self.ctx.append_basic_block(f, "pbchk");
        let bt_bb = self.ctx.append_basic_block(f, "pbt");
        let bf_bb = self.ctx.append_basic_block(f, "pbf");
        let i_bb = self.ctx.append_basic_block(f, "pi");
        let m = self.ctx.append_basic_block(f, "pm");
        let is_s = self.builder.build_int_compare(IntPredicate::EQ, tag, self.ctx.i32_type().const_int(T_STR as u64, false), "is").unwrap();
        let _ = self.builder.build_conditional_branch(is_s, s_bb, arr_chk);
        // ===== 数组：循环打印 [a, b, c]，元素递归调用自身 =====
        self.builder.position_at_end(a_bb);
        let arrp = self.load_p(v);
        let ap = self.builder.build_pointer_cast(arrp, self.xval_ptr(), "par").unwrap();
        let alen = self.load_i(v);
        let lb = self.builder.build_global_string_ptr("[", "plb").unwrap();
        let sep_s = self.builder.build_global_string_ptr(", ", "pls").unwrap();
        let rb = self.builder.build_global_string_ptr("]", "prb").unwrap();
        let _ = self.builder.build_call(self.printf, &[lb.as_pointer_value().into()], "pal");
        let _ = self.builder.build_unconditional_branch(a_cond);
        self.builder.position_at_end(a_cond);
        let phi = self.builder.build_phi(self.ctx.i64_type(), "pai2").unwrap();
        phi.add_incoming(&[(&self.ctx.i64_type().const_int(0, false), a_bb)]);
        let ival = phi.as_basic_value().into_int_value();
        let lt = self.builder.build_int_compare(IntPredicate::SLT, ival, alen, "palt").unwrap();
        let _ = self.builder.build_conditional_branch(lt, a_sepchk, a_tail);
        self.builder.position_at_end(a_sepchk);
        let has_prev = self.builder.build_int_compare(IntPredicate::NE, ival, self.ctx.i64_type().const_int(0, false), "pahp").unwrap();
        let _ = self.builder.build_conditional_branch(has_prev, a_sep, a_el);
        self.builder.position_at_end(a_sep);
        let _ = self.builder.build_call(self.printf, &[sep_s.as_pointer_value().into()], "pasep");
        let _ = self.builder.build_unconditional_branch(a_el);
        self.builder.position_at_end(a_el);
        let elem = unsafe { self.builder.build_gep(self.xval_ty, ap, &[ival], "pae2") }.unwrap();
        let _ = self.builder.build_call(f, &[elem.into()], "parc");
        let ai1 = self.builder.build_int_add(ival, self.ctx.i64_type().const_int(1, false), "pai").unwrap();
        phi.add_incoming(&[(&ai1, a_el)]);
        let _ = self.builder.build_unconditional_branch(a_cond);
        self.builder.position_at_end(a_tail);
        let _ = self.builder.build_call(self.printf, &[rb.as_pointer_value().into()], "parb");
        let _ = self.builder.build_unconditional_branch(m);
        self.builder.position_at_end(s_bb);
        let pv = self.load_p(v);
        let _ = self.builder.build_call(self.printf, &[fs.as_pointer_value().into(), pv.into()], "ps");
        let _ = self.builder.build_unconditional_branch(m);
        self.builder.position_at_end(arr_chk);
        let is_a = self.builder.build_int_compare(IntPredicate::EQ, tag, self.ctx.i32_type().const_int(T_ARRAY as u64, false), "ia").unwrap();
        let _ = self.builder.build_conditional_branch(is_a, a_bb, d_chk);
        self.builder.position_at_end(d_chk);
        let is_d = self.builder.build_int_compare(IntPredicate::EQ, tag, self.ctx.i32_type().const_int(T_DICT as u64, false), "isd").unwrap();
        let _ = self.builder.build_conditional_branch(is_d, d_bb, f_chk);
        self.builder.position_at_end(d_bb);
        {
            // 对标解释器 fmt_value：遍历槽位打印 {k: v, ...}（键为 C 串，值递归调用自身）
            let db = self.builder.build_pointer_cast(self.load_p(v), self.ctx.i64_type().ptr_type(inkwell::AddressSpace::from(0)), "dc").unwrap();
            let cnt = self.builder.build_load(self.ctx.i64_type(), db, "dcnt").unwrap().into_int_value();
            let lb = self.builder.build_global_string_ptr("{", "pdlb").unwrap();
            let sep_s = self.builder.build_global_string_ptr(", ", "pdls").unwrap();
            let rb = self.builder.build_global_string_ptr("}", "pdrb").unwrap();
            let kf = self.builder.build_global_string_ptr("%s: ", "pdkf").unwrap();
            let slots = unsafe { self.builder.build_gep(self.ctx.i8_type(), self.load_p(v), &[self.ctx.i64_type().const_int(16, false)], "pdsp") }.unwrap();
            let _ = self.builder.build_call(self.printf, &[lb.as_pointer_value().into()], "pdl");
            let d_cond = self.ctx.append_basic_block(f, "pdc");
            let d_sepchk = self.ctx.append_basic_block(f, "pdsc");
            let d_sep = self.ctx.append_basic_block(f, "pds");
            let d_el = self.ctx.append_basic_block(f, "pde");
            let d_tail = self.ctx.append_basic_block(f, "pdt");
            let _ = self.builder.build_unconditional_branch(d_cond);
            self.builder.position_at_end(d_cond);
            let phi = self.builder.build_phi(self.ctx.i64_type(), "pdi").unwrap();
            phi.add_incoming(&[(&self.ctx.i64_type().const_int(0, false), d_bb)]);
            let dival = phi.as_basic_value().into_int_value();
            let dlt = self.builder.build_int_compare(IntPredicate::SLT, dival, cnt, "pdlt").unwrap();
            let _ = self.builder.build_conditional_branch(dlt, d_sepchk, d_tail);
            self.builder.position_at_end(d_sepchk);
            let dhasprev = self.builder.build_int_compare(IntPredicate::NE, dival, self.ctx.i64_type().const_int(0, false), "pdhp").unwrap();
            let _ = self.builder.build_conditional_branch(dhasprev, d_sep, d_el);
            self.builder.position_at_end(d_sep);
            let _ = self.builder.build_call(self.printf, &[sep_s.as_pointer_value().into()], "pdsep");
            let _ = self.builder.build_unconditional_branch(d_el);
            self.builder.position_at_end(d_el);
            {
                let doff = self.builder.build_int_mul(dival, self.ctx.i64_type().const_int(40, false), "pdof").unwrap();
                let slotp = unsafe { self.builder.build_gep(self.ctx.i8_type(), slots, &[doff], "pdsp2") }.unwrap();
                let kp = self.builder.build_load(self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), slotp, "pdk").unwrap();
                let valp = unsafe { self.builder.build_gep(self.ctx.i8_type(), slotp, &[self.ctx.i64_type().const_int(8, false)], "pdvp") }.unwrap();
                let valx = self.builder.build_pointer_cast(valp, self.xval_ptr(), "pdvx").unwrap();
                let _ = self.builder.build_call(self.printf, &[kf.as_pointer_value().into(), kp.into()], "pdk2");
                let _ = self.builder.build_call(f, &[valx.into()], "pdr");
                let di1 = self.builder.build_int_add(dival, self.ctx.i64_type().const_int(1, false), "pdi2").unwrap();
                phi.add_incoming(&[(&di1, d_el)]);
                let _ = self.builder.build_unconditional_branch(d_cond);
            }
            self.builder.position_at_end(d_tail);
            let _ = self.builder.build_call(self.printf, &[rb.as_pointer_value().into()], "pdrb2");
            let _ = self.builder.build_unconditional_branch(m);
        }
        self.builder.position_at_end(f_chk);
        let is_f = self.builder.build_int_compare(IntPredicate::EQ, tag, self.ctx.i32_type().const_int(T_FLOAT as u64, false), "if").unwrap();
        let r_chk = self.ctx.append_basic_block(f, "prchk");
        let _ = self.builder.build_conditional_branch(is_f, f_bb, r_chk);
        // range：缓冲 [i64 lo][i64 hi]，打印 "lo..hi"（对标解释器 fmt_value）
        self.builder.position_at_end(r_chk);
        let is_r = self.builder.build_int_compare(IntPredicate::EQ, tag, self.ctx.i32_type().const_int(T_RANGE as u64, false), "ir").unwrap();
        let rv_bb = self.ctx.append_basic_block(f, "pr");
        let n_chk = self.ctx.append_basic_block(f, "pnchk");
        let _ = self.builder.build_conditional_branch(is_r, rv_bb, n_chk);
        // null：打印 "null"（对标解释器 fmt_value）
        self.builder.position_at_end(n_chk);
        let is_n = self.builder.build_int_compare(IntPredicate::EQ, tag, self.ctx.i32_type().const_int(T_NULL as u64, false), "in").unwrap();
        let n_bb = self.ctx.append_basic_block(f, "pn");
        let _ = self.builder.build_conditional_branch(is_n, n_bb, b_chk);
        self.builder.position_at_end(n_bb);
        {
            let nb = self.builder.build_global_string_ptr("null", "pnb").unwrap();
            let _ = self.builder.build_call(self.printf, &[fs.as_pointer_value().into(), nb.as_pointer_value().into()], "pn2");
            let _ = self.builder.build_unconditional_branch(m);
        }
        self.builder.position_at_end(rv_bb);
        {
            let rrp = self.load_p(v);
            let rf = self.builder.build_global_string_ptr("%lld..%lld", "prf").unwrap();
            let lo_p = self.builder.build_pointer_cast(rrp, self.ctx.i64_type().ptr_type(inkwell::AddressSpace::from(0)), "prlo").unwrap();
            let lo_v = self.builder.build_load(self.ctx.i64_type(), lo_p, "prlov").unwrap().into_int_value();
            let hi_p = unsafe { self.builder.build_gep(self.ctx.i64_type(), lo_p, &[self.ctx.i64_type().const_int(1, false)], "prhi") }.unwrap();
            let hi_v = self.builder.build_load(self.ctx.i64_type(), hi_p, "prhiv").unwrap().into_int_value();
            let _ = self.builder.build_call(self.printf, &[rf.as_pointer_value().into(), lo_v.into(), hi_v.into()], "prr");
            let _ = self.builder.build_unconditional_branch(m);
        }
        self.builder.position_at_end(f_bb);
        let fv = self.load_f(v);
        let s = self.builder.build_call(self.xdtoa, &[fv.into()], "pfd").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let _ = self.builder.build_call(self.printf, &[fs.as_pointer_value().into(), s.into()], "pf");
        let _ = self.builder.build_unconditional_branch(m);
        // bool：打印 true/false（对标解释器 fmt_value）
        self.builder.position_at_end(b_chk);
        let is_b = self.builder.build_int_compare(IntPredicate::EQ, tag, self.ctx.i32_type().const_int(T_BOOL as u64, false), "ib").unwrap();
        let bval = self.ctx.append_basic_block(f, "pbv");
        let _ = self.builder.build_conditional_branch(is_b, bval, i_bb);
        self.builder.position_at_end(bval);
        let bv = self.load_i(v);
        let bnonzero = self.builder.build_int_compare(IntPredicate::NE, bv, self.ctx.i64_type().const_int(0, false), "pbv2").unwrap();
        let _ = self.builder.build_conditional_branch(bnonzero, bt_bb, bf_bb);
        self.builder.position_at_end(bt_bb);
        {
            let tb = self.builder.build_global_string_ptr("true", "pbt2").unwrap();
            let _ = self.builder.build_call(self.printf, &[fs.as_pointer_value().into(), tb.as_pointer_value().into()], "pbt3");
            let _ = self.builder.build_unconditional_branch(m);
        }
        self.builder.position_at_end(bf_bb);
        {
            let fb = self.builder.build_global_string_ptr("false", "pbf2").unwrap();
            let _ = self.builder.build_call(self.printf, &[fs.as_pointer_value().into(), fb.as_pointer_value().into()], "pbf3");
            let _ = self.builder.build_unconditional_branch(m);
        }
        self.builder.position_at_end(i_bb);
        let iv = self.load_i(v);
        let _ = self.builder.build_call(self.printf, &[fl.as_pointer_value().into(), iv.into()], "pi");
        let _ = self.builder.build_unconditional_branch(m);
        self.builder.position_at_end(m);
        let _ = self.builder.build_return(None);
        self.builder.position_at_end(cur_bb);
        f
    }

    fn set_dict(&self, slot: PointerValue<'ctx>, p: PointerValue<'ctx>) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_DICT as u64, false));
        let _ = self.builder.build_store(self.gep(slot, 3), p);
    }
    fn set_range(&self, slot: PointerValue<'ctx>, p: PointerValue<'ctx>) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_RANGE as u64, false));
        let _ = self.builder.build_store(self.gep(slot, 3), p);
    }
    fn set_null(&self, slot: PointerValue<'ctx>) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_NULL as u64, false));
    }
    fn set_ptr(&self, slot: PointerValue<'ctx>, v: inkwell::values::IntValue<'ctx>) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_PTR as u64, false));
        let _ = self.builder.build_store(self.gep(slot, 1), v);
    }
    fn set_closure(&self, slot: PointerValue<'ctx>) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_CLOSURE as u64, false));
    }

    // ==================== 一级函数值 / 运行时闭包对象（对标解释器 Value::Lambda）====================
    // 布局：{ i8* fnptr, i64 nparams(自身形参数,不含捕获), i64 ncapts, i64 capt[ncapts](外层槽地址) }
    // lambda 动态调用走派发 thunk __lthunkN(ctx, params...)：从 ctx 装载捕获槽尾随传给真身；
    // 具名函数值走 __fthunkN(ctx, params...)：忽略 ctx 直接转发。闭包对象指针存 xval slot[1]。
    fn build_closure_obj(&self, fptr: inkwell::values::PointerValue<'ctx>, nparams: u64, capts: &[(String, PointerValue<'ctx>)]) -> inkwell::values::PointerValue<'ctx> {
        let i64t = self.ctx.i64_type();
        let i8pt = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
        let nc = capts.len() as u64;
        let bytes = i64t.const_int(24 + 8 * nc, false);
        let raw = self.builder.build_call(self.malloc, &[bytes.into()], "clo").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let obj = self.builder.build_pointer_cast(raw, i8pt, "clob").unwrap();
        let fptr8 = self.builder.build_pointer_cast(fptr, i8pt, "clof").unwrap();
        let _ = self.builder.build_store(unsafe { self.builder.build_gep(i8pt, obj, &[i64t.const_int(0, false)], "clofg") }.unwrap(), fptr8);
        let obji = self.builder.build_pointer_cast(obj, i64t.ptr_type(inkwell::AddressSpace::from(0)), "cloi").unwrap();
        let _ = self.builder.build_store(unsafe { self.builder.build_gep(i64t, obji, &[i64t.const_int(1, false)], "clonp") }.unwrap(), i64t.const_int(nparams, false));
        let _ = self.builder.build_store(unsafe { self.builder.build_gep(i64t, obji, &[i64t.const_int(2, false)], "clonc") }.unwrap(), i64t.const_int(nc, false));
        for (i, (_, cs)) in capts.iter().enumerate() {
            let cp = unsafe { self.builder.build_gep(i64t, obji, &[i64t.const_int(3 + i as u64, false)], "cloc") }.unwrap();
            let _ = self.builder.build_store(cp, self.builder.build_ptr_to_int(*cs, i64t, "cloca").unwrap());
        }
        obj
    }

    fn store_closure_obj(&self, slot: PointerValue<'ctx>, fptr: inkwell::values::PointerValue<'ctx>, nparams: u64, capts: &[(String, PointerValue<'ctx>)]) {
        let obj = self.build_closure_obj(fptr, nparams, capts);
        self.set_closure(slot);
        let addr = self.builder.build_ptr_to_int(obj, self.ctx.i64_type(), "cloa").unwrap();
        let _ = self.builder.build_store(self.gep(slot, 1), addr);
    }

    fn load_closure_obj(&self, fslot: PointerValue<'ctx>) -> inkwell::values::PointerValue<'ctx> {
        let addr = self.load_i(fslot);
        self.builder.build_int_to_ptr(addr, self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), "clolo").unwrap()
    }

    fn load_obj_i64(&self, obj: inkwell::values::PointerValue<'ctx>, idx: u64) -> inkwell::values::IntValue<'ctx> {
        let i64t = self.ctx.i64_type();
        let obji = self.builder.build_pointer_cast(obj, i64t.ptr_type(inkwell::AddressSpace::from(0)), "cloip").unwrap();
        let p = unsafe { self.builder.build_gep(i64t, obji, &[i64t.const_int(idx, false)], "cloig") }.unwrap();
        self.builder.build_load(i64t, p, "clol").unwrap().into_int_value()
    }

    fn load_obj_fptr(&self, obj: inkwell::values::PointerValue<'ctx>) -> inkwell::values::PointerValue<'ctx> {
        let p = unsafe { self.builder.build_gep(self.ctx.i8_type(), obj, &[self.ctx.i64_type().const_int(0, false)], "clofg") }.unwrap();
        self.builder.build_load(self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), p, "clofl").unwrap().into_pointer_value()
    }

    // 派发 thunk：__lthunkN(ctx, 自身参数...) → 从 ctx 闭包对象装载捕获槽，尾随传给真身 lambda
    fn ensure_lambda_thunk(&mut self, fv: inkwell::values::FunctionValue<'ctx>, own: usize, ncaps: usize) -> inkwell::values::FunctionValue<'ctx> {
        let i64t = self.ctx.i64_type();
        let i8pt = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
        let mut tys: Vec<inkwell::types::BasicMetadataTypeEnum> = vec![i8pt.into()];
        for _ in 0..own { tys.push(self.xval_ptr().into()); }
        let ft = self.xval_ptr().fn_type(&tys, false);
        let sym = format!("__lthunk{}", self.lambda_count);
        self.lambda_count += 1;
        let th = self.module.add_function(&sym, ft, None);
        let saved = self.builder.get_insert_block().unwrap();
        let bb = self.ctx.append_basic_block(th, "entry");
        self.builder.position_at_end(bb);
        let ctxp = th.get_nth_param(0).unwrap().into_pointer_value();
        let obji = self.builder.build_pointer_cast(ctxp, i64t.ptr_type(inkwell::AddressSpace::from(0)), "tobj").unwrap();
        let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = Vec::new();
        for i in 0..own { cargs.push(th.get_nth_param(i as u32 + 1).unwrap().into()); }
        for i in 0..ncaps {
            let p = unsafe { self.builder.build_gep(i64t, obji, &[i64t.const_int(3 + i as u64, false)], "tcg") }.unwrap();
            let a = self.builder.build_load(i64t, p, "tcl").unwrap().into_int_value();
            let ap = self.builder.build_int_to_ptr(a, self.xval_ptr(), "tcp").unwrap();
            cargs.push(ap.into());
        }
        let r = self.builder.build_call(fv, &cargs, "tcr").unwrap();
        let rv = r.try_as_basic_value().unwrap_basic();
        let _ = self.builder.build_return(Some(&rv));
        self.builder.position_at_end(saved);
        th
    }

    // 具名函数 thunk：__fthunkN(ctx, params...) → 忽略 ctx 直接转发（缓存复用）
    fn ensure_fn_thunk(&mut self, sym: &str, fv: inkwell::values::FunctionValue<'ctx>, n: u64) -> inkwell::values::FunctionValue<'ctx> {
        if let Some(t) = self.fn_thunks.get(sym).cloned() { return t; }
        let i8pt = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
        let mut tys: Vec<inkwell::types::BasicMetadataTypeEnum> = vec![i8pt.into()];
        for _ in 0..n { tys.push(self.xval_ptr().into()); }
        let ft = self.xval_ptr().fn_type(&tys, false);
        let tsym = format!("__fthunk{}", sym.replace("::", "__"));
        let th = self.module.add_function(&tsym, ft, None);
        let saved = self.builder.get_insert_block().unwrap();
        let bb = self.ctx.append_basic_block(th, "entry");
        self.builder.position_at_end(bb);
        let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = Vec::new();
        for i in 0..n { cargs.push(th.get_nth_param(i as u32 + 1).unwrap().into()); }
        let r = self.builder.build_call(fv, &cargs, "ftr").unwrap();
        let rv = r.try_as_basic_value().unwrap_basic();
        let _ = self.builder.build_return(Some(&rv));
        self.builder.position_at_end(saved);
        self.fn_thunks.insert(sym.to_string(), th);
        th
    }

    // 具名函数作为值：0 捕获闭包对象（fnptr = 转发 thunk）
    fn make_fn_closure(&mut self, slot: PointerValue<'ctx>, sym: &str) {
        let fv = self.fns.get(sym).cloned().unwrap();
        let n = fv.count_params() as u64;
        let th = self.ensure_fn_thunk(sym, fv, n);
        self.store_closure_obj(slot, th.as_global_value().as_pointer_value(), n, &[]);
    }

    // 间接调用：fslot 持有闭包（T_CLOSURE + slot[1]=对象指针）。
    // 调用约定 = (ctx=闭包对象, 实参...)，返回 xval_ptr；运行时校验参数量。
    fn gen_closure_call(&mut self, slot: PointerValue<'ctx>, fslot: PointerValue<'ctx>, args: &[Expr]) -> Result<(), String> {
        let i64t = self.ctx.i64_type();
        let obj = self.load_closure_obj(fslot);
        let nparams = self.load_obj_i64(obj, 1);
        let expected = i64t.const_int(args.len() as u64, false);
        let ok = self.builder.build_int_compare(IntPredicate::EQ, expected, nparams, "clook").unwrap();
        let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
        let okb = self.ctx.append_basic_block(parent, "clok");
        let badb = self.ctx.append_basic_block(parent, "clobb");
        let _ = self.builder.build_conditional_branch(ok, okb, badb);
        self.builder.position_at_end(badb);
        let msg = self.builder.build_global_string_ptr("runtime error: closure param count mismatch\n", "clomsg").unwrap();
        let _ = self.builder.build_call(self.printf, &[msg.as_pointer_value().into()], "clomp");
        let _ = self.builder.build_call(self.ext("exit"), &[self.ctx.i32_type().const_int(70, false).into()], "cloex");
        let _ = self.builder.build_unreachable();
        self.builder.position_at_end(okb);
        let fptr = self.load_obj_fptr(obj);
        let mut tys: Vec<inkwell::types::BasicMetadataTypeEnum> = vec![self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)).into()];
        let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = vec![obj.into()];
        for a in args {
            let av = self.gen_expr(a)?;
            tys.push(self.xval_ptr().into());
            cargs.push(av.into());
        }
        let fnty = self.xval_ptr().fn_type(&tys, false);
        let call = self.builder.build_indirect_call(fnty, fptr, &cargs, "cloc").unwrap();
        let rv = call.try_as_basic_value().unwrap_basic().into_pointer_value();
        self.copy(slot, rv);
        Ok(())
    }

    // map/reduce/filter 回调解析：优先静态 lambda（last_lambda / lambda_fn），
    // 否则把实参当函数值：具名函数（包 0 捕获闭包）或持有闭包的变量（槽里取对象）
    fn resolve_callback(&mut self, arg: &Expr) -> Result<Cb<'ctx>, String> {
        if let Some((fv, capts)) = self.last_lambda.take() { return Ok(Cb::Static(fv, capts)); }
        match arg {
            Expr::Ident(id, _) => {
                let name = interner().lookup(*id);
                if let Some((fv, capts)) = self.lambda_fn.get(&name).cloned() { return Ok(Cb::Static(fv, capts)); }
                if let Some(fv) = self.fns.get(&name).cloned() {
                    let n = fv.count_params() as u64;
                    let th = self.ensure_fn_thunk(&name, fv, n);
                    let obj = self.build_closure_obj(th.as_global_value().as_pointer_value(), n, &[]);
                    return Ok(Cb::Dyn(obj));
                }
                let fslot = self.vars.get(&name).cloned()
                    .or_else(|| self.mod_globals.get(&name).map(|gv| gv.as_pointer_value()));
                if let Some(fs) = fslot { return Ok(Cb::Dyn(self.load_closure_obj(fs))); }
                Err(format!("{} 不是可调用的函数值", name))
            }
            _ => Err("回调必须是 lambda 或函数值".to_string()),
        }
    }

    fn to_i64(&self, ptr: PointerValue<'ctx>) -> inkwell::values::IntValue<'ctx> {
        let fv = self.to_f64(ptr);
        self.builder.build_float_to_signed_int(fv, self.ctx.i64_type(), "toi").unwrap()
    }
    // dict 线性查找：返回 val slot 指针（找不到返回 null）
    fn dict_find(&mut self, d: PointerValue<'ctx>, key: PointerValue<'ctx>) -> PointerValue<'ctx> {
        let i8ty = self.ctx.i8_type();
        let i64ty = self.ctx.i64_type();
        let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
        let db = self.builder.build_pointer_cast(d, i64ty.ptr_type(inkwell::AddressSpace::from(0)), "dfc").unwrap();
        let cnt = self.builder.build_load(i64ty, db, "dfcnt").unwrap().into_int_value();
        let slots = unsafe { self.builder.build_gep(i8ty, d, &[i64ty.const_int(16, false)], "dfsp") }.unwrap();
        let iv = self.alloc(i64ty, "dfi");
        let _ = self.builder.build_store(iv, i64ty.const_int(0, false));
        let res = self.alloc(self.xval_ptr(), "dfr");
        let _ = self.builder.build_store(res, self.xval_ptr().const_null());
        let head = self.ctx.append_basic_block(parent, "dfh");
        let body = self.ctx.append_basic_block(parent, "dfb");
        let found = self.ctx.append_basic_block(parent, "dff");
        let inc = self.ctx.append_basic_block(parent, "dfi2");
        let done = self.ctx.append_basic_block(parent, "dfd");
        let _ = self.builder.build_unconditional_branch(head);
        self.builder.position_at_end(head);
        let cur = self.builder.build_load(i64ty, iv, "cur").unwrap().into_int_value();
        let cond = self.builder.build_int_compare(IntPredicate::SLT, cur, cnt, "dfc2").unwrap();
        let _ = self.builder.build_conditional_branch(cond, body, done);
        self.builder.position_at_end(body);
        let off = self.builder.build_int_mul(cur, i64ty.const_int(40, false), "dfo").unwrap();
        let slotp = unsafe { self.builder.build_gep(i8ty, slots, &[off], "dfsp2") }.unwrap();
        let kp = self.builder.build_load(i8ty.ptr_type(inkwell::AddressSpace::from(0)), slotp, "dfk").unwrap().into_pointer_value();
        let cmp = self.builder.build_call(self.strcmp, &[kp.into(), key.into()], "dfc3").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
        let eq = self.builder.build_int_compare(IntPredicate::EQ, cmp, self.ctx.i32_type().const_int(0, false), "dfe").unwrap();
        let _ = self.builder.build_conditional_branch(eq, found, inc);
        self.builder.position_at_end(found);
        let valp = unsafe { self.builder.build_gep(i8ty, slotp, &[i64ty.const_int(8, false)], "dfv") }.unwrap();
        let _ = self.builder.build_store(res, self.builder.build_pointer_cast(valp, self.xval_ptr(), "dfvp").unwrap());
        let _ = self.builder.build_unconditional_branch(done);
        self.builder.position_at_end(inc);
        let c1 = self.builder.build_int_add(cur, i64ty.const_int(1, false), "dfc4").unwrap();
        let _ = self.builder.build_store(iv, c1);
        let _ = self.builder.build_unconditional_branch(head);
        self.builder.position_at_end(done);
        self.builder.build_load(self.xval_ptr(), res, "dfr2").unwrap().into_pointer_value()
    }
    // match 字面量比较
    fn pat_lit_eq(&mut self, sv: PointerValue<'ctx>, v: &Value) -> inkwell::values::IntValue<'ctx> {
        match v {
            Value::Int(n) => {
                let iv = self.load_i(sv);
                self.builder.build_int_compare(IntPredicate::EQ, iv, self.ctx.i64_type().const_int(*n as i64 as u64, false), "pe").unwrap()
            }
            Value::Int64(n) => {
                let iv = self.load_i(sv);
                self.builder.build_int_compare(IntPredicate::EQ, iv, self.ctx.i64_type().const_int(*n as u64, false), "pe").unwrap()
            }
            Value::Float(f) => {
                let fv = self.to_f64(sv);
                self.builder.build_float_compare(FloatPredicate::OEQ, fv, self.ctx.f64_type().const_float(*f), "pe").unwrap()
            }
            Value::String(s) => {
                let p1 = self.load_p(sv);
                let g = self.builder.build_global_string_ptr(s.as_str(), "pk").unwrap();
                let cmp = self.builder.build_call(self.strcmp, &[p1.into(), g.as_pointer_value().into()], "pcm").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                self.builder.build_int_compare(IntPredicate::EQ, cmp, self.ctx.i32_type().const_int(0, false), "pe").unwrap()
            }
            Value::Bool(b) => {
                let iv = self.load_i(sv);
                self.builder.build_int_compare(IntPredicate::EQ, iv, self.ctx.i64_type().const_int(if *b { 1 } else { 0 }, false), "pe").unwrap()
            }
            Value::Null => {
                let iv = self.load_i(sv);
                self.builder.build_int_compare(IntPredicate::EQ, iv, self.ctx.i64_type().const_int(0, false), "pe").unwrap()
            }
            _ => self.ctx.bool_type().const_int(0, false),
        }
    }
    // 字典模式子集匹配：subject 须为字典且包含全部模式键，各值递归匹配（对标解释器 match_dict_pat）
    fn pat_dict_match(&mut self, sv: PointerValue<'ctx>, fields: &[(String, MatchPat)]) -> Result<inkwell::values::IntValue<'ctx>, String> {
        let parent = self.builder.get_insert_block().unwrap().get_parent().unwrap();
        let res = self.alloc(self.ctx.i32_type(), "pdmr");
        let _ = self.builder.build_store(res, self.ctx.i32_type().const_int(0, false));
        // subject 必须是字典，否则不匹配
        let tg = self.tag(sv);
        let isd = self.builder.build_int_compare(IntPredicate::EQ, tg, self.ctx.i32_type().const_int(T_DICT as u64, false), "pdmd").unwrap();
        let fail = self.ctx.append_basic_block(parent, "pdmf");
        let chk0 = self.ctx.append_basic_block(parent, "pdm0");
        let allpass = self.ctx.append_basic_block(parent, "pdma");
        let done = self.ctx.append_basic_block(parent, "pdmz");
        let _ = self.builder.build_conditional_branch(isd, chk0, fail);
        // 逐字段：dict_find 找键 → 对值递归匹配子模式；键缺失 → fail
        let mut next = chk0;
        if fields.is_empty() {
            self.builder.position_at_end(next);
            let _ = self.builder.build_unconditional_branch(allpass);
        } else {
            let n = fields.len();
            for (i, (k, p)) in fields.iter().enumerate() {
                self.builder.position_at_end(next);
                let keyp = self.builder.build_global_string_ptr(k, "pdmk").unwrap().as_pointer_value();
                let vp = self.dict_find(self.load_p(sv), keyp);
                let isn = self.builder.build_is_null(vp, "pdmn").unwrap();
                let fbb = self.ctx.append_basic_block(parent, "pdmfk");
                let vbb = self.ctx.append_basic_block(parent, "pdmv");
                let _ = self.builder.build_conditional_branch(isn, fbb, vbb);
                self.builder.position_at_end(vbb);
                let cond = match p {
                    MatchPat::Wildcard => self.ctx.bool_type().const_int(1, false),
                    MatchPat::Lit(v) => self.pat_lit_eq(vp, v),
                    MatchPat::Range(lo, hi) => self.pat_range(vp, *lo, *hi),
                    MatchPat::Dict(sub) => self.pat_dict_match(vp, sub)?,
                };
                next = if i + 1 < n { self.ctx.append_basic_block(parent, "pdmnx") } else { allpass };
                let _ = self.builder.build_conditional_branch(cond, next, fbb);
                self.builder.position_at_end(fbb);
                let _ = self.builder.build_unconditional_branch(done);
            }
        }
        self.builder.position_at_end(allpass);
        let _ = self.builder.build_store(res, self.ctx.i32_type().const_int(1, false));
        let _ = self.builder.build_unconditional_branch(done);
        self.builder.position_at_end(fail);
        let _ = self.builder.build_unconditional_branch(done);
        self.builder.position_at_end(done);
        let r = self.builder.build_load(self.ctx.i32_type(), res, "pdmr2").unwrap().into_int_value();
        Ok(self.builder.build_int_compare(IntPredicate::NE, r, self.ctx.i32_type().const_int(0, false), "pdmb").unwrap())
    }
    fn pat_range(&mut self, sv: PointerValue<'ctx>, lo: f64, hi: f64) -> inkwell::values::IntValue<'ctx> {
        let fv = self.to_f64(sv);
        let c1 = self.builder.build_float_compare(FloatPredicate::OGE, fv, self.ctx.f64_type().const_float(lo), "pr1").unwrap();
        let c2 = self.builder.build_float_compare(FloatPredicate::OLE, fv, self.ctx.f64_type().const_float(hi), "pr2").unwrap();
        self.builder.build_and(c1, c2, "pr").unwrap()
    }
    // 收集闭包自由变量（body 引用、外部 vars、非参数/self）
    fn collect_free_vars(&self, stmts: &[Stmt], seen: &std::collections::HashSet<String>, out: &mut Vec<(String, PointerValue<'ctx>)>) {
        for s in stmts {
            match s {
                Stmt::Let(id, e, _) | Stmt::Const(id, e, _) => { self.collect_free_expr(e, seen, out); }
                Stmt::Expr(e, _) => { self.collect_free_expr(e, seen, out); }
                Stmt::Print(a, _) => { for x in a { self.collect_free_expr(x, seen, out); } }
                Stmt::If(c, t, el, els, _) => {
                    self.collect_free_expr(c, seen, out);
                    for b in t { self.collect_free_vars(std::slice::from_ref(b), seen, out); }
                    for (c2, b) in el { self.collect_free_expr(c2, seen, out); self.collect_free_vars(b, seen, out); }
                    for x in els { self.collect_free_vars(std::slice::from_ref(x), seen, out); }
                }
                Stmt::While(c, b, _) => { self.collect_free_expr(c, seen, out); self.collect_free_vars(b, seen, out); }
                Stmt::For(_, st, en, b, _) => {
                    self.collect_free_expr(st, seen, out);
                    self.collect_free_expr(en, seen, out);
                    self.collect_free_vars(b, seen, out);
                }
                Stmt::Return(e, _) => { if let Some(x) = e { self.collect_free_expr(x, seen, out); } }
                Stmt::Yield(e, _) => { self.collect_free_expr(e, seen, out); }
                Stmt::Throw(e, _) => { self.collect_free_expr(e, seen, out); }
                Stmt::Try { body, .. } | Stmt::UnsafeBlock(body, _) | Stmt::Scope(body, _) | Stmt::TideBlock(body, _) => { self.collect_free_vars(body, seen, out); }
                _ => {}
            }
        }
    }
    fn collect_free_expr(&self, e: &Expr, seen: &std::collections::HashSet<String>, out: &mut Vec<(String, PointerValue<'ctx>)>) {
        match e {
            Expr::Ident(id, _) => {
                let n = interner().lookup(*id);
                if !seen.contains(&n) && n != "self" {
                    if let Some(slot) = self.vars.get(&n).cloned() {
                        if !out.iter().any(|(x, _)| x == &n) { out.push((n, slot)); }
                    }
                }
            }
            Expr::Assign(id, v, _) => {
                // 赋值目标本身也可能是自由变量（闭包内改捕获槽，如 count = count + 1）
                let n = interner().lookup(*id);
                if !seen.contains(&n) && n != "self" {
                    if let Some(slot) = self.vars.get(&n).cloned() {
                        if !out.iter().any(|(x, _)| x == &n) { out.push((n, slot)); }
                    }
                }
                self.collect_free_expr(v, seen, out);
            }
            Expr::BinOp(a, _, b, _) => { self.collect_free_expr(a, seen, out); self.collect_free_expr(b, seen, out); }
            Expr::Neg(x, _) | Expr::Not(x, _) | Expr::BitNot(x, _) | Expr::Cast(x, _, _) | Expr::AddrOf(x, _) | Expr::RawAddr(x, _) | Expr::AddrOfMut(x, _) | Expr::Deref(x, _) | Expr::WeakRef(x, _) | Expr::Anchor(x, _, _) => { self.collect_free_expr(x, seen, out); }
            Expr::Index(a, i, _) => { self.collect_free_expr(a, seen, out); self.collect_free_expr(i, seen, out); }
            Expr::IndexAssign(a, i, v, _) => { self.collect_free_expr(a, seen, out); self.collect_free_expr(i, seen, out); self.collect_free_expr(v, seen, out); }
            Expr::Array(els, _) => { for x in els { self.collect_free_expr(x, seen, out); } }
            Expr::Dict(pairs, _) => { for (_, x) in pairs { self.collect_free_expr(x, seen, out); } }
            Expr::Call(name, args, _) => {
                // 被调者是 String 名字（非 Expr）：高阶场景下可能是捕获来的函数参数/变量，
                // 如 fn compose(f, g) { return fn(x){ f(g(x)) } } —— 不捕获则 lambda 内报「函数不存在: f」
                if !seen.contains(name) && name != "self" {
                    if let Some(slot) = self.vars.get(name).cloned() {
                        if !out.iter().any(|(x, _)| x == name) { out.push((name.clone(), slot)); }
                    }
                }
                for x in args { self.collect_free_expr(x, seen, out); }
            }
            Expr::Member(o, _, _) | Expr::PrivateMember(o, _, _) => { self.collect_free_expr(o, seen, out); }
            Expr::MemberAssign(o, _, v, _) | Expr::PrivateMemberAssign(o, _, v, _) => { self.collect_free_expr(o, seen, out); self.collect_free_expr(v, seen, out); }
            Expr::MethodCall(o, _, args, _) => { self.collect_free_expr(o, seen, out); for x in args { self.collect_free_expr(x, seen, out); } }
            Expr::Range(a, b, _) => { self.collect_free_expr(a, seen, out); self.collect_free_expr(b, seen, out); }
            Expr::NewArena(_, _, args, _) => { for x in args { self.collect_free_expr(x, seen, out); } }
            Expr::Match(sj, arms, _) => { self.collect_free_expr(sj, seen, out); for (_, x) in arms { self.collect_free_expr(x, seen, out); } }
            Expr::Lambda(f, _) => { self.collect_free_vars(&f.body, seen, out); }
            Expr::DerefAssign(x, v, _) => { self.collect_free_expr(x, seen, out); self.collect_free_expr(v, seen, out); }
            _ => {}
        }
    }

    /// std 根目录解析：exe 同级 → 工作目录 → 各自的 target/release/std（xc.exe 在仓库根、
    /// std 只随 target/release 部署时，前两级都不存在曾致整个 std 模块静默缺失）
    fn find_stddir(exe_dir: &Path, cwd: &Path) -> PathBuf {
        for base in [exe_dir, cwd] {
            if base.join("std").is_dir() { return base.join("std"); }
        }
        for base in [cwd, exe_dir] {
            let p = base.join("target").join("release").join("std");
            if p.is_dir() { return p; }
        }
        cwd.join("std")
    }

    fn collect_imports(&mut self, ast: &[Stmt]) {
        let exe_dir = env::current_exe().ok()
            .and_then(|e| e.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        for st in ast {
            if let Stmt::ImportItem { parts, names, .. } = st {
                let p: Vec<String> = parts.iter().filter(|s| s.as_str() != "*").cloned().collect();
                if p.is_empty() { continue; }
                let full = p.join("::");
                // 模块可能是目录（<base>/<sub>/ 下多个 .x）或单文件（<base>/<sub>.x）
                if p[0] == "std" {
                    // exe 同级 std 优先（target/release/std），回退工作目录 std（根目录 xc.exe 副本的 exe_dir 无 std）
                    let stddir = Self::find_stddir(&exe_dir, &cwd);
                    let mut base = stddir;
                    for seg in &p[1..] { base = base.join(seg); }
                    self.load_module(&base, &full, names.as_ref());
                } else if p[0] == "lib" {
                    // 先定 lib 基目录（工作目录优先，回退 exe 同级），再拼子路径交给 load_module 判目录/单文件
                    let libdir = if cwd.join("lib").is_dir() { cwd.join("lib") } else { exe_dir.join("lib") };
                    let mut base = libdir;
                    for seg in &p[1..] { base = base.join(seg); }
                    self.load_module(&base, &full, names.as_ref());
                } else {
                    // 顶层模块：目录(<X>/<sub>)或单文件(<X>.x / <X>/<sub>.x)均算存在；工作目录优先，回退 exe 同级
                    let mut base = cwd.join(&p[0]);
                    for seg in &p[1..] { base = base.join(seg); }
                    let file_form = PathBuf::from(format!("{}.x", base.to_string_lossy()));
                    if !(base.is_dir() || file_form.is_file()) {
                        base = exe_dir.join(&p[0]);
                        for seg in &p[1..] { base = base.join(seg); }
                    }
                    self.load_module(&base, &full, names.as_ref());
                }
            }
        }
    }

    fn collect_module_refs(&mut self, ast: &[Stmt]) {
        // 模块依赖闭合：主文件与已加载模块函数体可能引用未显式 import 的其他模块（如 std.data._hchar）
        let exe_dir = env::current_exe().ok()
            .and_then(|e| e.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));
        let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut tried: HashSet<String> = HashSet::new();
        loop {
            let mut refs: Vec<String> = Vec::new();
            for st in ast { Self::scan_stmt_module_refs(st, &mut refs); }
            for (_m, fns) in &self.mods {
                for (_n, _p, body) in fns {
                    for st in body { Self::scan_stmt_module_refs(st, &mut refs); }
                }
            }
            let mut added = false;
            for r in refs {
                let parts: Vec<&str> = r.split("::").collect();
                if parts.len() < 2 { continue; }
                let mname = parts[..parts.len() - 1].join("::");
                if mname.is_empty() || self.mods.contains_key(&mname) { continue; }
                // 加载失败（文件/目录不存在）的模块名只尝试一次，否则本轮又 added=true 死循环
                if !tried.insert(mname.clone()) { continue; }
                let before = self.mods.len();
                if parts[0] == "std" {
                    let mut base = Self::find_stddir(&exe_dir, &cwd);
                    // 对标解释器 lazy_ensure_module：沿前缀向上初始化，std 根目录也要加载，
                    // 否则模块内裸名调用（如 statistics.x 里的 sort()，定义于 std/stats.x）无法解析
                    if self.mods.contains_key("std") == false && tried.insert("std".to_string()) {
                        let stdroot = base.clone();
                        self.load_module(&stdroot, "std", None);
                    }
                    for seg in &parts[1..parts.len() - 1] { base = base.join(seg); }
                    self.load_module(&base, &mname, None);
                    added |= self.mods.len() > before;
                } else if parts[0] == "lib" {
                    let libdir = if cwd.join("lib").is_dir() { cwd.join("lib") } else { exe_dir.join("lib") };
                    let mut base = libdir;
                    for seg in &parts[1..parts.len() - 1] { base = base.join(seg); }
                    self.load_module(&base, &mname, None);
                    added |= self.mods.len() > before;
                }
            }
            if !added { break; }
        }
    }

    fn scan_stmt_module_refs(st: &crate::Stmt, out: &mut Vec<String>) {
        match st {
            crate::Stmt::Let(_, e, _) | crate::Stmt::Const(_, e, _) | crate::Stmt::Expr(e, _)
            | crate::Stmt::Return(Some(e), _) | crate::Stmt::Yield(e, _) => {
                Self::scan_expr_module_refs(e, out);
            }
            crate::Stmt::Throw(e, _) => { Self::scan_expr_module_refs(e.as_ref(), out); }
            crate::Stmt::Print(a, _) => { for x in a { Self::scan_expr_module_refs(x, out); } }
            crate::Stmt::If(c, t, el, els, _) => {
                Self::scan_expr_module_refs(c, out);
                for b in t { Self::scan_stmt_module_refs(b, out); }
                for (c2, b) in el { Self::scan_expr_module_refs(c2, out); for x in b { Self::scan_stmt_module_refs(x, out); } }
                for x in els { Self::scan_stmt_module_refs(x, out); }
            }
            crate::Stmt::While(c, b, _) => {
                Self::scan_expr_module_refs(c, out);
                for x in b { Self::scan_stmt_module_refs(x, out); }
            }
            crate::Stmt::For(_, s2, e, b, _) => {
                Self::scan_expr_module_refs(s2, out);
                Self::scan_expr_module_refs(e, out);
                for x in b { Self::scan_stmt_module_refs(x, out); }
            }
            crate::Stmt::Try { body, handler, .. } => {
                for x in body { Self::scan_stmt_module_refs(x, out); }
                for x in handler { Self::scan_stmt_module_refs(x, out); }
            }
            crate::Stmt::UnsafeBlock(b, _) | crate::Stmt::Scope(b, _) | crate::Stmt::TideBlock(b, _) => {
                for x in b { Self::scan_stmt_module_refs(x, out); }
            }
            crate::Stmt::Class(def, _) => {
                if let Some(f) = &def.constructor { for x in &f.body { Self::scan_stmt_module_refs(x, out); } }
                for (_k, f) in &def.methods { for x in &f.body { Self::scan_stmt_module_refs(x, out); } }
            }
            _ => {}
        }
    }

    fn scan_expr_module_refs(e: &crate::Expr, out: &mut Vec<String>) {
        match e {
            crate::Expr::Call(n, args, _) => {
                if n.contains("::") { out.push(n.clone()); }
                for a in args { Self::scan_expr_module_refs(a, out); }
            }
            crate::Expr::Neg(x, _) | crate::Expr::Not(x, _) | crate::Expr::BitNot(x, _) | crate::Expr::Cast(x, _, _)
            | crate::Expr::Deref(x, _) | crate::Expr::AddrOf(x, _) | crate::Expr::RawAddr(x, _)
            | crate::Expr::AddrOfMut(x, _) | crate::Expr::WeakRef(x, _) | crate::Expr::Anchor(x, _, _) => {
                Self::scan_expr_module_refs(x.as_ref(), out);
            }
            crate::Expr::BinOp(a, _, b, _) => {
                Self::scan_expr_module_refs(a.as_ref(), out);
                Self::scan_expr_module_refs(b.as_ref(), out);
            }
            crate::Expr::Assign(_, v, _) | crate::Expr::DerefAssign(_, v, _) => Self::scan_expr_module_refs(v.as_ref(), out),
            crate::Expr::Index(a, i, _) => {
                Self::scan_expr_module_refs(a.as_ref(), out); Self::scan_expr_module_refs(i.as_ref(), out);
            }
            crate::Expr::IndexAssign(a, i, v, _) => {
                Self::scan_expr_module_refs(a.as_ref(), out);
                Self::scan_expr_module_refs(i.as_ref(), out);
                Self::scan_expr_module_refs(v.as_ref(), out);
            }
            crate::Expr::Member(o, _, _) | crate::Expr::PrivateMember(o, _, _) => Self::scan_expr_module_refs(o.as_ref(), out),
            crate::Expr::MemberAssign(o, _, v, _) | crate::Expr::PrivateMemberAssign(o, _, v, _) => {
                Self::scan_expr_module_refs(o.as_ref(), out); Self::scan_expr_module_refs(v.as_ref(), out);
            }
            crate::Expr::MethodCall(o, _, args, _) => {
                Self::scan_expr_module_refs(o.as_ref(), out);
                for a in args { Self::scan_expr_module_refs(a, out); }
            }
            crate::Expr::Array(els, _) => { for x in els { Self::scan_expr_module_refs(x, out); } }
            crate::Expr::Dict(pairs, _) => { for (_, x) in pairs { Self::scan_expr_module_refs(x, out); } }
            crate::Expr::Lambda(f, _) => { for b in &f.body { Self::scan_stmt_module_refs(b, out); } }
            crate::Expr::Match(sj, arms, _) => {
                Self::scan_expr_module_refs(sj.as_ref(), out);
                for (_, x) in arms { Self::scan_expr_module_refs(x, out); }
            }
            crate::Expr::NewArena(_, _, args, _) => { for x in args { Self::scan_expr_module_refs(x, out); } }
            crate::Expr::Range(a, b, _) => {
                Self::scan_expr_module_refs(a.as_ref(), out);
                Self::scan_expr_module_refs(b.as_ref(), out);
            }
            _ => {}
        }
    }

    fn load_module(&mut self, base: &Path, full: &str, names: Option<&Vec<String>>) {
        if base.is_dir() {
            self.load_module_dir(base, full, names);
        } else {
            let f = PathBuf::from(format!("{}.x", base.to_string_lossy()));
            self.load_module_file(&f, full, names);
        }
    }

    fn load_module_file(&mut self, fp: &Path, full: &str, names: Option<&Vec<String>>) {
        let content = match crate::read_source_to_string(&fp.to_string_lossy()) { Ok(c) => c, Err(_) => return };
        let t = Tokenizer::new(&content);
        let mut p = Parser::new(t);
        let stmts = p.parse_program();
        for s in stmts {
            match s {
                Stmt::FnDef(name, params, _modes, body, _ret, _line) => {
                    if let Some(ns) = names { if !ns.contains(&name) { continue; } }
                    if !body.iter().all(|b| Self::stmt_supported(b)) { continue; }
                    self.mods.entry(full.to_string()).or_default().push((name.clone(), params, body));
                    let call = format!("{}::{}", full, name);
                    let sym = format!("{}__{}", full.replace("::", "__"), name);
                    self.mod_names.insert(call.clone(), sym.clone());
                    if let Some(rest) = full.strip_prefix("std::") {
                        self.mod_names.insert(format!("{}::{}", rest, name), sym.clone());
                    }
                    self.mod_names.insert(name.clone(), sym);
                }
                Stmt::Const(id, expr, _) => {
                    let cn = interner().lookup(id);
                    if let Some(ns) = names { if !ns.contains(&cn) { continue; } }
                    self.mod_consts.insert(format!("{}::{}", full, cn), expr);
                }
                Stmt::Let(id, expr, _) => {
                    let cn = interner().lookup(id);
                    self.mod_lets.insert(format!("{}::{}", full, cn), expr.clone());
                }
                Stmt::Class(def, _) => {
                    if let Some(ns) = names { if !ns.contains(&def.name) { continue; } }
                    if !Self::class_ok(&def) { continue; }
                    self.mod_classes.entry(full.to_string()).or_default().push(def);
                }
                _ => {}
            }
        }
    }

    fn load_module_dir(&mut self, dir: &Path, full: &str, names: Option<&Vec<String>>) {
        let mut files: Vec<String> = match fs::read_dir(dir) {
            Ok(rd) => rd.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".x"))
                .collect(),
            Err(_) => return,
        };
        files.sort();
        if let Some(pos) = files.iter().position(|f| f == "init.x") {
            files.remove(pos);
            files.insert(0, "init.x".to_string());
        }
        for f in &files {
            let fp = dir.join(f);
            let content = match crate::read_source_to_string(&fp.to_string_lossy()) { Ok(c) => c, Err(_) => continue };
            let t = Tokenizer::new(&content);
            let mut p = Parser::new(t);
            let stmts = p.parse_program();
            for s in stmts {
                match s {
                    Stmt::FnDef(name, params, _modes, body, _ret, _line) => {
                        if let Some(ns) = names { if !ns.contains(&name) { continue; } }
                        if !body.iter().all(|b| Self::stmt_supported(b)) { continue; }
                        self.mods.entry(full.to_string()).or_default().push((name.clone(), params, body));
                        let call = format!("{}::{}", full, name);
                        let sym = format!("{}__{}", full.replace("::", "__"), name);
                        self.mod_names.insert(call.clone(), sym.clone());
                        if let Some(rest) = full.strip_prefix("std::") {
                            self.mod_names.insert(format!("{}::{}", rest, name), sym.clone());
                        }
                        self.mod_names.insert(name.clone(), sym);
                    }
                    Stmt::Const(id, expr, _) => {
                        let cn = interner().lookup(id);
                        if let Some(ns) = names { if !ns.contains(&cn) { continue; } }
                        self.mod_consts.insert(format!("{}::{}", full, cn), expr);
                    }
                    Stmt::Let(id, expr, _) => {
                        let cn = interner().lookup(id);
                        self.mod_lets.insert(format!("{}::{}", full, cn), expr.clone());
                    }
                    Stmt::Class(def, _) => {
                        if let Some(ns) = names { if !ns.contains(&def.name) { continue; } }
                        if !Self::class_ok(&def) { continue; }
                        self.mod_classes.entry(full.to_string()).or_default().push(def);
                    }
                    _ => {}
                }
            }
        }
    }

    fn filter_module_deps(&mut self) {
        let mut compiled: HashSet<String> = HashSet::new();
        loop {
            let mut changed = false;
            let snapshot: Vec<(String, String, Vec<String>, Vec<Stmt>)> = self.mods.iter()
                .flat_map(|(m, fns)| fns.iter().map(move |(n, p, b)| (m.clone(), n.clone(), p.clone(), b.clone())))
                .collect();
            for (m, n, p, b) in snapshot {
                let sym = format!("{}__{}", m.replace("::", "__"), n);
                if compiled.contains(&sym) { continue; }
                if self.module_fn_ok(&p, &b, &m, &n, &compiled) {
                    compiled.insert(sym);
                    changed = true;
                }
            }
            if !changed { break; }
        }
        for (m, fns) in self.mods.iter_mut() {
            let before = fns.len();
            let dropped: Vec<String> = fns.iter().filter(|(n, _, _)| !compiled.contains(&format!("{}__{}", m.replace("::", "__"), n))).map(|(n, _, _)| n.clone()).collect();
            fns.retain(|(n, _, _)| compiled.contains(&format!("{}__{}", m.replace("::", "__"), n)));
            if fns.len() < before {
                eprintln!("[cg] drop: module {} discarded {} fn(s): {}", m, before - fns.len(), dropped.join(","));
            }
        }
        self.mod_names.retain(|_, sym| compiled.contains(sym));
    }

    fn module_fn_ok(&self, params: &[String], body: &[Stmt], cur_mod: &str, cur_fn: &str, compiled: &HashSet<String>) -> bool {
        let mut vars: HashSet<String> = params.iter().cloned().collect();
        self.precheck_stmts(body, &mut vars, cur_mod, cur_fn, compiled)
    }

    fn precheck_stmts(&self, stmts: &[Stmt], vars: &mut HashSet<String>, cm: &str, cf: &str, compiled: &HashSet<String>) -> bool {
        for s in stmts {
            match s {
                Stmt::Let(id, e, _) | Stmt::Const(id, e, _) => {
                    if !self.precheck_expr(e, vars, cm, cf, compiled) { return false; }
                    vars.insert(interner().lookup(*id));
                }
                Stmt::Expr(e, _) => { if !self.precheck_expr(e, vars, cm, cf, compiled) { return false; } }
                Stmt::Print(a, _) => { for x in a { if !self.precheck_expr(x, vars, cm, cf, compiled) { return false; } } }
                Stmt::If(c, t, el, els, _) => {
                    if !self.precheck_expr(c, vars, cm, cf, compiled) { return false; }
                    let mut tv = vars.clone();
                    for b in t { if !self.precheck_stmts(std::slice::from_ref(b), &mut tv, cm, cf, compiled) { return false; } }
                    for (c2, b) in el { if !self.precheck_expr(c2, &tv, cm, cf, compiled) { return false; } let mut ev = tv.clone(); if !self.precheck_stmts(b, &mut ev, cm, cf, compiled) { return false; } }
                    for x in els { let mut ev = tv.clone(); if !self.precheck_stmts(std::slice::from_ref(x), &mut ev, cm, cf, compiled) { return false; } }
                }
                Stmt::While(c, b, _) => {
                    if !self.precheck_expr(c, vars, cm, cf, compiled) { return false; }
                    if !self.precheck_stmts(b, &mut vars.clone(), cm, cf, compiled) { return false; }
                }
                Stmt::For(id, st, en, b, _) => {
                    if !self.precheck_expr(st, vars, cm, cf, compiled) || !self.precheck_expr(en, vars, cm, cf, compiled) { return false; }
                    let mut v2 = vars.clone();
                    v2.insert(interner().lookup(*id));
                    if !self.precheck_stmts(b, &mut v2, cm, cf, compiled) { return false; }
                }
                Stmt::Return(e, _) => { if let Some(x) = e { if !self.precheck_expr(x, vars, cm, cf, compiled) { return false; } } }
                Stmt::Throw(e, _) => { if !self.precheck_expr(e, vars, cm, cf, compiled) { return false; } }
                Stmt::Try { body, catch_var, handler, .. } => {
                    if !self.precheck_stmts(body, &mut vars.clone(), cm, cf, compiled) { return false; }
                    let mut hv = vars.clone();
                    if let Some(cv) = catch_var { hv.insert(cv.clone()); }
                    if !self.precheck_stmts(handler, &mut hv, cm, cf, compiled) { return false; }
                }
                _ => {}
            }
        }
        true
    }

    fn precheck_expr(&self, e: &Expr, vars: &HashSet<String>, cm: &str, cf: &str, compiled: &HashSet<String>) -> bool {
        match e {
            Expr::Ident(id, _) => {
                let n = interner().lookup(*id);
                if n.contains("::") { self.mod_consts.contains_key(&n) || self.mod_lets.contains_key(&n) }
                else { vars.contains(&n) || self.fns.contains_key(n.as_str()) }
            }
            Expr::Assign(id, v, _) => {
                let an = interner().lookup(*id);
                (vars.contains(&an) || (an.contains("::") && self.mod_lets.contains_key(&an))) && self.precheck_expr(v, vars, cm, cf, compiled)
            },
            Expr::Call(n, args, _) => {
                let self_sym = format!("{}__{}", cm.replace("::", "__"), cf);
                let target: Option<String> = if n.contains("::") {
                    if n.starts_with("os::") || n.starts_with("dl_") || n.starts_with("net_") { return args.iter().all(|a| self.precheck_expr(a, vars, cm, cf, compiled)); } // 系统内建，走 gen_lib_func
                    else { self.mod_names.get(n).cloned() }
                } else {
                    if n.starts_with("dl_") || n.starts_with("os::") || n.starts_with("os.") || n.starts_with("net_") { return args.iter().all(|a| self.precheck_expr(a, vars, cm, cf, compiled)); }
                    if n == "print" || n == "printnw" || n == "printnowrap" || n == "to_float" || n == "to_int" || n == "len" || n == "index_of" || n == "split_str" || n == "dict_copy" || n == "dict_deepcopy" || n == "keys" || n == "abs" || n == "type" || n == "to_str" || n == "to_bool" || n == "input" || n == "exit" || n == "substr" || n == "ord" || n == "chr" || n == "str_to_num" || n == "win_create" || n == "win_next" || n == "win_flush" || n == "win_wbuf" || n == "watermark" || n == "tide_mode" || n == "wh_alloc" || n == "wh_read" || n == "wh_write" { return args.iter().all(|a| self.precheck_expr(a, vars, cm, cf, compiled)); }
                    // 一级函数值：被调者是变量/具名函数值 → 间接调用，只需实参合法
                    if vars.contains(n) || self.mod_globals.contains_key(n) || self.mod_lets.contains_key(n) || self.fns.contains_key(n.as_str()) { return args.iter().all(|a| self.precheck_expr(a, vars, cm, cf, compiled)); }
                    // 裸名回退：模块内裸名可能指向其他已加载模块的函数（裸键注册），与 gen 期 mod_names.get(n) 对齐
                    self.mod_names.get(&format!("{}::{}", cm, n)).cloned().or_else(|| self.mod_names.get(n).cloned())
                };
                let same_mod = target.as_ref().map(|s| self.mods.get(cm).map(|fns| fns.iter().any(|(n, _, _)| format!("{}__{}", cm.replace("::", "__"), n) == *s)).unwrap_or(false)).unwrap_or(false);
                let ok = match target.as_ref() { Some(s) => *s == self_sym || same_mod || compiled.contains(s), None => false };
                let aok = args.iter().all(|a| self.precheck_expr(a, vars, cm, cf, compiled));
                ok && aok
            }
            Expr::Neg(x, _) | Expr::Not(x, _) | Expr::BitNot(x, _) => self.precheck_expr(x, vars, cm, cf, compiled),
            Expr::BinOp(a, _, b, _) => self.precheck_expr(a, vars, cm, cf, compiled) && self.precheck_expr(b, vars, cm, cf, compiled),
            Expr::Cast(x, _, _) => self.precheck_expr(x, vars, cm, cf, compiled),
            Expr::Index(a, i, _) => self.precheck_expr(a, vars, cm, cf, compiled) && self.precheck_expr(i, vars, cm, cf, compiled),
            Expr::IndexAssign(a, i, v, _) => self.precheck_expr(a, vars, cm, cf, compiled) && self.precheck_expr(i, vars, cm, cf, compiled) && self.precheck_expr(v, vars, cm, cf, compiled),
            Expr::Array(els, _) => els.iter().all(|x| self.precheck_expr(x, vars, cm, cf, compiled)),
            Expr::NewArena(_, _, args, _) => args.iter().all(|x| self.precheck_expr(x, vars, cm, cf, compiled)),
            Expr::Member(o, _, _) => self.precheck_expr(o, vars, cm, cf, compiled),
            Expr::MemberAssign(o, _, v, _) => self.precheck_expr(o, vars, cm, cf, compiled) && self.precheck_expr(v, vars, cm, cf, compiled),
            Expr::MethodCall(o, mname, args, _) => {
                // 模块对象方法调用（如 os.system / std.io.xxx 的点号形式）：对象是已知模块即放行
                if let Expr::Ident(nm, _) = o.as_ref() {
                    let nm_s = interner().lookup(*nm);
                    if self.mod_names.contains_key(&nm_s) || self.mods.contains_key(&nm_s) || nm_s == "os" {
                        return args.iter().all(|a| self.precheck_expr(a, vars, cm, cf, compiled));
                    }
                }
                self.precheck_expr(o, vars, cm, cf, compiled) && args.iter().all(|x| self.precheck_expr(x, vars, cm, cf, compiled))
            }
            _ => true,
        }
    }

    fn class_ok(def: &crate::ClassDef) -> bool {
        if let Some(f) = &def.constructor { if !f.body.iter().all(|b| Self::stmt_supported(b)) { return false; } }
        for (_k, f) in &def.methods { if !f.body.iter().all(|b| Self::stmt_supported(b)) { return false; } }
        true
    }

    fn stmt_supported(st: &Stmt) -> bool {
        match st {
            Stmt::Let(_, e, _) | Stmt::Const(_, e, _) => Self::expr_supported(e),
            Stmt::Expr(e, _) => Self::expr_supported(e),
            Stmt::Print(args, _) => args.iter().all(|a| Self::expr_supported(a)),
            Stmt::If(c, t, elifs, els, _) => {
                Self::expr_supported(c)
                    && t.iter().all(Self::stmt_supported)
                    && elifs.iter().all(|(c, b)| Self::expr_supported(c) && b.iter().all(Self::stmt_supported))
                    && els.iter().all(Self::stmt_supported)
            }
            Stmt::While(c, b, _) => Self::expr_supported(c) && b.iter().all(Self::stmt_supported),
            Stmt::For(_, s, e, b, _) => Self::expr_supported(s) && Self::expr_supported(e) && b.iter().all(Self::stmt_supported),
            Stmt::Yield(e, _) => Self::expr_supported(e),
            Stmt::Throw(e, _) => Self::expr_supported(e),
            Stmt::Try { body, handler, .. } => {
                body.iter().all(Self::stmt_supported) && handler.iter().all(Self::stmt_supported)
            }
            Stmt::UnsafeBlock(b, _) | Stmt::Scope(b, _) | Stmt::TideBlock(b, _) => b.iter().all(Self::stmt_supported),
            Stmt::Ebb(_) => true,
            Stmt::Return(e, _) => e.as_ref().map_or(true, |x| Self::expr_supported(x)),
            Stmt::Break(_) | Stmt::Continue(_) | Stmt::ImportItem { .. } => true,
            Stmt::Class(_, _) => true,
            _ => false,
        }
    }
    fn expr_supported(e: &Expr) -> bool {
        match e {
            Expr::Number(_, _) | Expr::Int64(_, _) | Expr::Float(_, _) | Expr::String(_, _)
            | Expr::RawString(_, _) | Expr::Bool(_, _) | Expr::Null(_) => true,
            Expr::Ident(_, _) => true,
            Expr::Neg(inner, _) | Expr::Not(inner, _) | Expr::BitNot(inner, _) => Self::expr_supported(inner),
            Expr::BinOp(a, _, b, _) => Self::expr_supported(a) && Self::expr_supported(b),
            Expr::Assign(_, v, _) => Self::expr_supported(v),
            Expr::Call(_, args, _) => args.iter().all(|a| Self::expr_supported(a)),
            Expr::Cast(inner, ty, _) => match ty.as_str() {
                "i32" | "int" | "i64" | "float" | "f64" | "double" | "bool" => Self::expr_supported(inner),
                _ => false,
            },
            Expr::Array(els, _) => els.iter().all(Self::expr_supported),
            Expr::Index(a, i, _) => Self::expr_supported(a) && Self::expr_supported(i),
            Expr::IndexAssign(a, i, v, _) => Self::expr_supported(a) && Self::expr_supported(i) && Self::expr_supported(v),
            Expr::NewArena(_, _, args, _) => args.iter().all(Self::expr_supported),
            Expr::Member(o, _, _) => Self::expr_supported(o),
            Expr::MemberAssign(o, _, v, _) => Self::expr_supported(o) && Self::expr_supported(v),
            Expr::MethodCall(o, _, args, _) => Self::expr_supported(o) && args.iter().all(Self::expr_supported),
            Expr::Dict(pairs, _) => pairs.iter().all(|(_, x)| Self::expr_supported(x)),
            Expr::Lambda(f, _) => f.body.iter().all(Self::stmt_supported),
            Expr::Match(sj, arms, _) => Self::expr_supported(sj) && arms.iter().all(|(_, x)| Self::expr_supported(x)),
            Expr::Range(a, b, _) => Self::expr_supported(a) && Self::expr_supported(b),
            Expr::Move(id, _) => Self::expr_supported(&Expr::Ident(*id, 0)),
            Expr::AddrOf(x, _) | Expr::RawAddr(x, _) | Expr::AddrOfMut(x, _) | Expr::Deref(x, _) | Expr::WeakRef(x, _) | Expr::Anchor(x, _, _) => Self::expr_supported(x),
            Expr::DerefAssign(x, v, _) => Self::expr_supported(x) && Self::expr_supported(v),
            Expr::PrivateMember(o, _, _) => Self::expr_supported(o),
            Expr::PrivateMemberAssign(o, _, v, _) => Self::expr_supported(o) && Self::expr_supported(v),
            _ => false,
        }
    }

    fn call_fn(&mut self, slot: PointerValue<'ctx>, sym: &str, args: &[Expr]) -> Result<(), String> {
        // 生成器函数：创建生成器对象（对标 make_generator）
        if self.gens.contains_key(sym) {
            return self.gen_generator_new(slot, sym, args);
        }
        let fv = self.fns.get(sym).cloned().ok_or_else(|| format!("函数不存在: {}", sym))?;
        // 参数数量检查：不匹配直接报错（对标解释器），避免生成非法调用 IR 导致 verify/opt 崩溃
        let nparams = fv.count_params() as usize;
        if args.len() != nparams {
            return Err(format!("参数数量不匹配：{} 需要 {} 个，实际 {} 个", sym, nparams, args.len()));
        }
        let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum> = Vec::new();
        for a in args {
            let av = self.gen_expr(a)?;
            cargs.push(av.into());
        }
        let call = self.builder.build_call(fv, &cargs, "call").unwrap();
        let rv = call.try_as_basic_value().unwrap_basic().into_pointer_value();
        self.copy(slot, rv);
        Ok(())
    }

    fn to_float(&mut self, slot: PointerValue<'ctx>, arg: &Expr) -> Result<(), String> {
        let av = self.gen_expr(arg)?;
        let at = self.tag(av);
        let is_f = self.builder.build_int_compare(IntPredicate::EQ, at, self.ctx.i32_type().const_int(T_FLOAT as u64, false), "isff").unwrap();
        let iv = self.load_i(av);
        let fv = self.builder.build_signed_int_to_float(iv, self.ctx.f64_type(), "tof").unwrap();
        let real_f = self.load_f(av);
        let sel = self.builder.build_select(is_f, real_f, fv, "sel").unwrap().into_float_value();
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(T_FLOAT as u64, false));
        let _ = self.builder.build_store(self.gep(slot, 2), sel);
        Ok(())
    }

    // ==================== dl_* / os::* 系统内建（对标解释器 lib_funcs）====================
    // extern 均在 compile() 中声明，这里按名取用
    fn ext(&self, name: &str) -> inkwell::values::FunctionValue<'ctx> {
        self.module.get_function(name).unwrap()
    }
    // 显式字节序列建全局常量（含内嵌 \0，如 UTF-16 字符串；build_global_string_ptr 会在首个 \0 截断）
    fn global_bytes(&self, bytes: &[u8], name: &str) -> inkwell::values::PointerValue<'ctx> {
        let arr = self.ctx.const_string(bytes, false);
        let g = self.module.add_global(arr.get_type(), Some(inkwell::AddressSpace::from(0)), name);
        g.set_initializer(&arr);
        g.set_alignment(2);
        g.as_pointer_value()
    }
    // UTF-8 → UTF-16（先取长度再转换），返回堆上 u16*（NUL 结尾）与字符数（含 NUL）
    fn utf8_to_wide_len(&mut self, s: PointerValue<'ctx>) -> (PointerValue<'ctx>, IntValue<'ctx>) {
        let i32t = self.ctx.i32_type();
        let mb = self.ext("MultiByteToWideChar");
        let c65001 = i32t.const_int(65001, false).into();
        let c0 = i32t.const_int(0, false).into();
        let cm1 = i32t.const_int((-1i64) as u64, false).into();
        let n = self.builder.build_call(mb, &[c65001, c0, s.into(), cm1, self.null_ptr().into(), i32t.const_int(0, false).into()], "wn").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
        let nb = self.builder.build_int_z_extend(n, self.ctx.i64_type(), "wnx").unwrap();
        let bytes = self.builder.build_int_mul(nb, self.ctx.i64_type().const_int(2, false), "wb").unwrap();
        let buf = self.builder.build_call(self.malloc, &[bytes.into()], "wbuf").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let buf16 = self.builder.build_pointer_cast(buf, self.ctx.i16_type().ptr_type(inkwell::AddressSpace::from(0)), "wb16").unwrap();
        let _ = self.builder.build_call(mb, &[c65001, c0, s.into(), cm1, buf16.into(), n.into()], "wc");
        (buf16, n)
    }
    fn utf8_to_wide(&mut self, s: PointerValue<'ctx>) -> PointerValue<'ctx> {
        self.utf8_to_wide_len(s).0
    }
    // UTF-16 → UTF-8，返回堆上 char*（NUL 结尾）
    fn wide_to_utf8(&mut self, w: PointerValue<'ctx>) -> PointerValue<'ctx> {
        let i32t = self.ctx.i32_type();
        let w2m = self.ext("WideCharToMultiByte");
        let c65001 = i32t.const_int(65001, false).into();
        let c0 = i32t.const_int(0, false).into();
        let cm1 = i32t.const_int((-1i64) as u64, false).into();
        let n = self.builder.build_call(w2m, &[c65001, c0, w.into(), cm1, self.null_ptr().into(), i32t.const_int(0, false).into(), self.null_ptr().into(), self.null_ptr().into()], "un").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
        let nb = self.builder.build_int_z_extend(n, self.ctx.i64_type(), "unx").unwrap();
        let buf = self.builder.build_call(self.malloc, &[nb.into()], "ubuf").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let _ = self.builder.build_call(w2m, &[c65001, c0, w.into(), cm1, buf.into(), n.into(), self.null_ptr().into(), self.null_ptr().into()], "uc");
        buf
    }
    // dl_call：按解释器语义传参（int/bool→i64，float→位型 i64，str→C 字符串指针），最多 14 参
    fn gen_dl_call(&mut self, slot: PointerValue<'ctx>, addr: &Expr, arr: &Expr) -> Result<(), String> {
        let i64t = self.ctx.i64_type();
        let av = self.gen_expr(addr)?;
        let ai = self.load_i(av);
        let arrv = self.gen_expr(arr)?;
        let len = self.load_i(arrv);
        let elems = self.load_p(arrv);
        let eptr = self.builder.build_pointer_cast(elems, self.xval_ptr(), "darrp").unwrap();
        let argty = i64t.array_type(14);
        let argbuf = self.alloc(argty, "dlargs");
        let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
        for i in 0..14usize {
            let cidx = i64t.const_int(i as u64, false);
            let slotp = unsafe { self.builder.build_gep(argty, argbuf, &[i64t.const_int(0, false), cidx], "dlas") }.unwrap();
            // 循环展开：i < len 时按 tag 装箱（int/bool→i64，float→位型，str→指针位型），否则置 0
            let cond = self.builder.build_int_compare(IntPredicate::ULT, i64t.const_int(i as u64, false), len, "dlc").unwrap();
            let fb = self.ctx.append_basic_block(f, "dlbf");
            let zb = self.ctx.append_basic_block(f, "dlbz");
            let mb = self.ctx.append_basic_block(f, "dlbm");
            let _ = self.builder.build_conditional_branch(cond, fb, zb);
            self.builder.position_at_end(fb);
            let el = unsafe { self.builder.build_gep(self.xval_ty, eptr, &[cidx], "dle") }.unwrap();
            let t = self.tag(el);
            let isf = self.builder.build_int_compare(IntPredicate::EQ, t, self.ctx.i32_type().const_int(T_FLOAT as u64, false), "dlf").unwrap();
            let iss = self.builder.build_int_compare(IntPredicate::EQ, t, self.ctx.i32_type().const_int(T_STR as u64, false), "dlsg").unwrap();
            let iv = self.load_i(el);
            let fv = self.load_f(el);
            let fbits = self.builder.build_bit_cast(fv, i64t, "dlfb").unwrap();
            let pv = self.load_p(el);
            let pbits = self.builder.build_ptr_to_int(pv, i64t, "dlpb").unwrap();
            let s1 = self.builder.build_select(iss, pbits, iv, "dlsl").unwrap();
            let s2 = self.builder.build_select(isf, fbits, s1, "dlsl2").unwrap().into_int_value();
            let _ = self.builder.build_store(slotp, s2);
            let _ = self.builder.build_unconditional_branch(mb);
            self.builder.position_at_end(zb);
            let _ = self.builder.build_store(slotp, i64t.const_int(0, false));
            let _ = self.builder.build_unconditional_branch(mb);
            self.builder.position_at_end(mb);
        }
        // 间接调用：fptr = addr，签名 i64(i64×14)
        let fnty = i64t.fn_type(&[i64t.into(); 14], false);
        let fptr = self.builder.build_int_to_ptr(ai, i64t.ptr_type(inkwell::AddressSpace::from(0)), "dlfp").unwrap();
        let args14: Vec<inkwell::values::BasicMetadataValueEnum> = (0..14usize)
            .map(|j| unsafe { self.builder.build_gep(argty, argbuf, &[i64t.const_int(0, false), i64t.const_int(j as u64, false)], "dlga").unwrap() })
            .map(|p| self.builder.build_load(i64t, p, "dlgv").unwrap().into())
            .collect();
        let r = self.builder.build_indirect_call(fnty, fptr, &args14, "dlrc").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(0, false));
        let _ = self.builder.build_store(self.gep(slot, 1), r);
        let _ = self.builder.build_store(self.gep(slot, 2), self.ctx.f64_type().const_float(0.0));
        let _ = self.builder.build_store(self.gep(slot, 3), self.null_ptr());
        Ok(())
    }

    // ==================== dl_* / os::* 分发入口 ====================
    // 运行时 i64 写入 int 槽位（对标 set_int，但值非编译期常量）
    fn set_i64_rt(&self, slot: PointerValue<'ctx>, v: IntValue<'ctx>) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(0, false));
        let _ = self.builder.build_store(self.gep(slot, 1), v);
    }
    // 运行时 i1 写入 bool 槽位
    fn set_bool_rt(&self, slot: PointerValue<'ctx>, b: IntValue<'ctx>) {
        let _ = self.builder.build_store(self.gep(slot, 0), self.ctx.i32_type().const_int(3, false));
        let _ = self.builder.build_store(self.gep(slot, 1), self.builder.build_int_z_extend(b, self.ctx.i64_type(), "bz").unwrap());
    }
    // 拷贝 s[from..from+len) 为 NUL 结尾堆字符串写入 dst
    fn emit_sub(&mut self, dst: PointerValue<'ctx>, s: PointerValue<'ctx>, from: IntValue<'ctx>, len: IntValue<'ctx>) {
        let i64t = self.ctx.i64_type();
        let i8t = self.ctx.i8_type();
        let buf = self.builder.build_call(self.malloc, &[self.builder.build_int_add(len, i64t.const_int(1, false), "esb").unwrap().into()], "esb2").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let src = unsafe { self.builder.build_gep(i8t, s, &[from], "esg") }.unwrap();
        let _ = self.builder.build_call(self.memcpy, &[buf.into(), src.into(), len.into()], "esm");
        let e = unsafe { self.builder.build_gep(i8t, buf, &[len], "ese") }.unwrap();
        let _ = self.builder.build_store(e, i8t.const_int(0, false));
        self.set_str_ptr(dst, buf);
    }
    // basename：最后一个分隔符之后的部分（无分隔符 = 全串）
    fn emit_basename(&mut self, dst: PointerValue<'ctx>, s: PointerValue<'ctx>, l: IntValue<'ctx>, sepidx: IntValue<'ctx>) {
        let i64t = self.ctx.i64_type();
        let start = self.builder.build_int_add(sepidx, i64t.const_int(1, false), "bns").unwrap();
        let len = self.builder.build_int_sub(l, start, "bnl").unwrap();
        self.emit_sub(dst, s, start, len);
    }
    // dirname：无分隔符 → ""；首位分隔符 → "/"；否则前缀 [0, sepidx)
    fn emit_dirname(&mut self, dst: PointerValue<'ctx>, s: PointerValue<'ctx>, sepidx: IntValue<'ctx>) {
        let i64t = self.ctx.i64_type();
        let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
        let zb = self.ctx.append_basic_block(f, "dnz");
        let rb = self.ctx.append_basic_block(f, "dnr");
        let rootb = self.ctx.append_basic_block(f, "dnrt");
        let preb = self.ctx.append_basic_block(f, "dnp");
        let mb = self.ctx.append_basic_block(f, "dnm");
        let has_sep = self.builder.build_int_compare(IntPredicate::NE, sepidx, i64t.const_int((-1i64) as u64, false), "dnhs").unwrap();
        let _ = self.builder.build_conditional_branch(has_sep, rb, zb);
        self.builder.position_at_end(zb);
        self.set_str(dst, "");
        let _ = self.builder.build_unconditional_branch(mb);
        self.builder.position_at_end(rb);
        let atroot = self.builder.build_int_compare(IntPredicate::EQ, sepidx, i64t.const_int(0, false), "dnr0").unwrap();
        let _ = self.builder.build_conditional_branch(atroot, rootb, preb);
        self.builder.position_at_end(rootb);
        self.set_str(dst, "/");
        let _ = self.builder.build_unconditional_branch(mb);
        self.builder.position_at_end(preb);
        self.emit_sub(dst, s, i64t.const_int(0, false), sepidx);
        let _ = self.builder.build_unconditional_branch(mb);
        self.builder.position_at_end(mb);
    }
    // win_* 事件入队辅助：HWND 入队尾部（容量 1024，满则丢弃）
    fn xwin_push(&self, f: inkwell::values::FunctionValue<'ctx>, hwnd: IntValue<'ctx>, t: IntValue<'ctx>, c: IntValue<'ctx>) {
        let i64t = self.ctx.i64_type();
        let i32t = self.ctx.i32_type();
        let evn = self.module.get_global("xwin_ev_n").unwrap().as_pointer_value();
        let count = self.builder.build_load(i64t, evn, "xwn").unwrap().into_int_value();
        let full = self.builder.build_int_compare(IntPredicate::SGE, count, i64t.const_int(1024, false), "xwf").unwrap();
        let skip = self.ctx.append_basic_block(f, "xws");
        let do_push = self.ctx.append_basic_block(f, "xwp");
        let endb = self.ctx.append_basic_block(f, "xwe");
        let _ = self.builder.build_conditional_branch(full, skip, do_push);
        self.builder.position_at_end(do_push);
        let hp = self.module.get_global("xwin_ev_h").unwrap().as_pointer_value();
        let tp = self.module.get_global("xwin_ev_t").unwrap().as_pointer_value();
        let cp = self.module.get_global("xwin_ev_c").unwrap().as_pointer_value();
        let hs = unsafe { self.builder.build_gep(i64t, hp, &[count], "xwh") }.unwrap();
        let _ = self.builder.build_store(hs, hwnd);
        let ts = unsafe { self.builder.build_gep(i32t, tp, &[count], "xwt") }.unwrap();
        let _ = self.builder.build_store(ts, t);
        let cs = unsafe { self.builder.build_gep(i32t, cp, &[count], "xwc") }.unwrap();
        let _ = self.builder.build_store(cs, c);
        let _ = self.builder.build_store(evn, self.builder.build_int_add(count, i64t.const_int(1, false), "xwn2").unwrap());
        let _ = self.builder.build_unconditional_branch(endb);
        self.builder.position_at_end(skip);
        let _ = self.builder.build_unconditional_branch(endb);
        self.builder.position_at_end(endb);
    }

    // 生成（一次）窗口回调 __xlang_wndproc(hwnd, msg, wp, lp)：WM_COMMAND 点击/WM_CLOSE 入队（对标解释器 xlang_wndproc）
    fn ensure_wndproc(&mut self) -> inkwell::values::FunctionValue<'ctx> {
        if let Some(f) = self.module.get_function("__xlang_wndproc") { return f; }
        let cur_bb = self.builder.get_insert_block().unwrap();
        let i32t = self.ctx.i32_type();
        let i64t = self.ctx.i64_type();
        let f = self.module.add_function("__xlang_wndproc", i64t.fn_type(&[i64t.into(), i32t.into(), i64t.into(), i64t.into()], false), None);
        let entry = self.ctx.append_basic_block(f, "entry");
        self.builder.position_at_end(entry);
        let hwnd = f.get_nth_param(0).unwrap().into_int_value();
        let msg = f.get_nth_param(1).unwrap().into_int_value();
        let wp = f.get_nth_param(2).unwrap().into_int_value();
        let lp = f.get_nth_param(3).unwrap().into_int_value();
        let is_close = self.builder.build_int_compare(IntPredicate::EQ, msg, i32t.const_int(0x0010, false), "xqc").unwrap();
        let is_cmd = self.builder.build_int_compare(IntPredicate::EQ, msg, i32t.const_int(0x0111, false), "xqm").unwrap();
        let cmdb = self.ctx.append_basic_block(f, "xwc");
        let closeb = self.ctx.append_basic_block(f, "xwk");
        let defb = self.ctx.append_basic_block(f, "xwd");
        let notc = self.ctx.append_basic_block(f, "xwk2");
        let _ = self.builder.build_conditional_branch(is_close, closeb, notc);
        self.builder.position_at_end(notc);
        let _ = self.builder.build_conditional_branch(is_cmd, cmdb, defb);
        // WM_CLOSE：入队 (hwnd,1,0)
        self.builder.position_at_end(closeb);
        self.xwin_push(f, hwnd, i32t.const_int(1, false), i32t.const_int(0, false));
        let _ = self.builder.build_return(Some(&i64t.const_int(0, false)));
        // WM_COMMAND：wp 低 16 位=控件 ID，高 16 位=通知码
        self.builder.position_at_end(cmdb);
        let ctrl = self.builder.build_and(wp, i64t.const_int(0xFFFF, false), "xqn").unwrap();
        let code = self.builder.build_and(self.builder.build_right_shift(wp, i64t.const_int(16, false), false, "xqs2").unwrap(), i64t.const_int(0xFFFF, false), "xqd").unwrap();
        let is_click = self.builder.build_int_compare(IntPredicate::EQ, code, i64t.const_int(0, false), "xql").unwrap();
        let is_sel = self.builder.build_int_compare(IntPredicate::EQ, code, i64t.const_int(1, false), "xqs").unwrap();
        let clickb = self.ctx.append_basic_block(f, "xqb");
        let selb = self.ctx.append_basic_block(f, "xqg");
        let cmdend = self.ctx.append_basic_block(f, "xqz");
        let cmdret = self.ctx.append_basic_block(f, "xqr");
        let _ = self.builder.build_conditional_branch(is_click, clickb, selb);
        // BN_CLICKED：入队 (hwnd,2,ctrl)
        self.builder.position_at_end(clickb);
        self.xwin_push(f, hwnd, i32t.const_int(2, false), self.builder.build_int_truncate(ctrl, i32t, "xqn2").unwrap());
        let _ = self.builder.build_return(Some(&i64t.const_int(0, false)));
        // SELCHANGE：类名过滤 ListBox（编辑框 EN_SETFOCUS 同码 1）
        self.builder.position_at_end(selb);
        let _ = self.builder.build_conditional_branch(is_sel, cmdend, cmdret);
        self.builder.position_at_end(cmdend);
        let hwndp = self.builder.build_int_to_ptr(hwnd, self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), "xqhp").unwrap();
        let ch = self.builder.build_call(self.ext("GetDlgItem"), &[hwndp.into(), self.builder.build_int_truncate(ctrl, i32t, "xqg2").unwrap().into()], "xqgi").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let hasnul = self.builder.build_is_not_null(ch, "xqgn").unwrap();
        let lbchk = self.ctx.append_basic_block(f, "xqlb");
        let _ = self.builder.build_conditional_branch(hasnul, lbchk, cmdret);
        self.builder.position_at_end(lbchk);
        let buf16 = self.builder.build_call(self.malloc, &[i64t.const_int(132, false).into()], "xqcn").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let _ = self.builder.build_call(self.ext("GetClassNameW"), &[ch.into(), buf16.into(), i32t.const_int(64, false).into()], "xqgc").unwrap();
        let listp = self.global_bytes("L\0i\0s\0t\0B\0o\0x\0\0\0".as_bytes(), "xqlbn");
        let u16p = self.ctx.i16_type().ptr_type(inkwell::AddressSpace::from(0));
        let eq = self.builder.build_call(self.ext("wcscmp"), &[self.builder.build_pointer_cast(buf16, u16p, "xqcp").unwrap().into(), self.builder.build_pointer_cast(listp, u16p, "xqlp").unwrap().into()], "xqeq").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
        let islb = self.builder.build_int_compare(IntPredicate::EQ, eq, i32t.const_int(0, false), "xqeq2").unwrap();
        let lbp = self.ctx.append_basic_block(f, "xqlp2");
        let _ = self.builder.build_conditional_branch(islb, lbp, cmdret);
        self.builder.position_at_end(lbp);
        self.xwin_push(f, hwnd, i32t.const_int(2, false), self.builder.build_int_truncate(ctrl, i32t, "xqn3").unwrap());
        let _ = self.builder.build_return(Some(&i64t.const_int(0, false)));
        self.builder.position_at_end(cmdret);
        let _ = self.builder.build_return(Some(&i64t.const_int(0, false)));
        // 默认分支
        self.builder.position_at_end(defb);
        let hwndp2 = self.builder.build_int_to_ptr(hwnd, self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), "xqhp2").unwrap();
        let dr = self.builder.build_call(self.ext("DefWindowProcW"), &[hwndp2.into(), msg.into(), wp.into(), lp.into()], "xqd2").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
        let _ = self.builder.build_return(Some(&dr));
        self.builder.position_at_end(cur_bb);
        f
    }

    // 生成（一次）__xwin_flush(hwnd)：压缩事件队列，删除该窗口的全部事件（对标解释器 win_flush）
    fn ensure_xwin_flush(&mut self) -> inkwell::values::FunctionValue<'ctx> {
        if let Some(f) = self.module.get_function("__xwin_flush") { return f; }
        let cur_bb = self.builder.get_insert_block().unwrap();
        let i64t = self.ctx.i64_type();
        let i32t = self.ctx.i32_type();
        let f = self.module.add_function("__xwin_flush", i32t.fn_type(&[i64t.into()], false), None);
        let entry = self.ctx.append_basic_block(f, "entry");
        self.builder.position_at_end(entry);
        let hwnd = f.get_nth_param(0).unwrap().into_int_value();
        let evn = self.module.get_global("xwin_ev_n").unwrap().as_pointer_value();
        let hp = self.module.get_global("xwin_ev_h").unwrap().as_pointer_value();
        let tp = self.module.get_global("xwin_ev_t").unwrap().as_pointer_value();
        let cp = self.module.get_global("xwin_ev_c").unwrap().as_pointer_value();
        let count = self.builder.build_load(i64t, evn, "xfc").unwrap().into_int_value();
        let ip = self.builder.build_alloca(i64t, "xfi").unwrap();
        let jp = self.builder.build_alloca(i64t, "xfj").unwrap();
        let _ = self.builder.build_store(ip, i64t.const_int(0, false));
        let _ = self.builder.build_store(jp, i64t.const_int(0, false));
        let head = self.ctx.append_basic_block(f, "xfh");
        let body = self.ctx.append_basic_block(f, "xfb");
        let keep = self.ctx.append_basic_block(f, "xfk");
        let dropb = self.ctx.append_basic_block(f, "xfd");
        let inc = self.ctx.append_basic_block(f, "xfn");
        let done = self.ctx.append_basic_block(f, "xfe");
        let _ = self.builder.build_unconditional_branch(head);
        self.builder.position_at_end(head);
        let j = self.builder.build_load(i64t, jp, "xfj2").unwrap().into_int_value();
        let more = self.builder.build_int_compare(IntPredicate::SLT, j, count, "xfm").unwrap();
        let _ = self.builder.build_conditional_branch(more, body, done);
        self.builder.position_at_end(body);
        let hj = self.builder.build_load(i64t, unsafe { self.builder.build_gep(i64t, hp, &[j], "xfhj") }.unwrap(), "xfh2").unwrap().into_int_value();
        let iskeep = self.builder.build_int_compare(IntPredicate::NE, hj, hwnd, "xfq").unwrap();
        let _ = self.builder.build_conditional_branch(iskeep, keep, dropb);
        self.builder.position_at_end(keep);
        let i = self.builder.build_load(i64t, ip, "xfi2").unwrap().into_int_value();
        let _ = self.builder.build_store(unsafe { self.builder.build_gep(i64t, hp, &[i], "xfki") }.unwrap(), hj);
        let _ = self.builder.build_store(unsafe { self.builder.build_gep(i32t, tp, &[i], "xfkt") }.unwrap(), self.builder.build_load(i32t, unsafe { self.builder.build_gep(i32t, tp, &[j], "xfkj") }.unwrap(), "xft2").unwrap().into_int_value());
        let _ = self.builder.build_store(unsafe { self.builder.build_gep(i32t, cp, &[i], "xfkc") }.unwrap(), self.builder.build_load(i32t, unsafe { self.builder.build_gep(i32t, cp, &[j], "xfkj2") }.unwrap(), "xfc2").unwrap().into_int_value());
        let _ = self.builder.build_store(ip, self.builder.build_int_add(i, i64t.const_int(1, false), "xfi3").unwrap());
        let _ = self.builder.build_unconditional_branch(inc);
        self.builder.position_at_end(dropb);
        let _ = self.builder.build_unconditional_branch(inc);
        self.builder.position_at_end(inc);
        let _ = self.builder.build_store(jp, self.builder.build_int_add(j, i64t.const_int(1, false), "xfj3").unwrap());
        let _ = self.builder.build_unconditional_branch(head);
        self.builder.position_at_end(done);
        let ni = self.builder.build_load(i64t, ip, "xfni").unwrap().into_int_value();
        let _ = self.builder.build_store(evn, ni);
        let _ = self.builder.build_return(Some(&i32t.const_int(1, false)));
        self.builder.position_at_end(cur_bb);
        f
    }

    // 生成（一次）__xwin_next(hwnd) -> i64：(type<<32)|ctrl，type=1 close / 2 click；
    // 阻塞泵：队列无本窗口事件时 GetMessage 阻塞等待（对标解释器 win_next）
    fn ensure_xwin_next(&mut self) -> inkwell::values::FunctionValue<'ctx> {
        if let Some(f) = self.module.get_function("__xwin_next") { return f; }
        let cur_bb = self.builder.get_insert_block().unwrap();
        let i64t = self.ctx.i64_type();
        let i32t = self.ctx.i32_type();
        let i8pt = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
        let f = self.module.add_function("__xwin_next", i64t.fn_type(&[i64t.into()], false), None);
        let entry = self.ctx.append_basic_block(f, "entry");
        self.builder.position_at_end(entry);
        let hwnd = f.get_nth_param(0).unwrap().into_int_value();
        let evn = self.module.get_global("xwin_ev_n").unwrap().as_pointer_value();
        let hp = self.module.get_global("xwin_ev_h").unwrap().as_pointer_value();
        let tp = self.module.get_global("xwin_ev_t").unwrap().as_pointer_value();
        let cp = self.module.get_global("xwin_ev_c").unwrap().as_pointer_value();
        let msg = self.builder.build_call(self.ext("calloc"), &[i64t.const_int(48, false).into(), i64t.const_int(1, false).into()], "xnmsg").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let jp = self.builder.build_alloca(i64t, "xnj").unwrap();
        let loopb = self.ctx.append_basic_block(f, "xnl");
        let scanh = self.ctx.append_basic_block(f, "xnsh");
        let scanb = self.ctx.append_basic_block(f, "xnsb");
        let found = self.ctx.append_basic_block(f, "xnf");
        let scann = self.ctx.append_basic_block(f, "xnsn");
        let pump = self.ctx.append_basic_block(f, "xnp");
        let _ = self.builder.build_unconditional_branch(loopb);
        self.builder.position_at_end(loopb);
        let _ = self.builder.build_store(jp, i64t.const_int(0, false));
        let _ = self.builder.build_unconditional_branch(scanh);
        self.builder.position_at_end(scanh);
        let count = self.builder.build_load(i64t, evn, "xnc").unwrap().into_int_value();
        let j = self.builder.build_load(i64t, jp, "xnj2").unwrap().into_int_value();
        let more = self.builder.build_int_compare(IntPredicate::SLT, j, count, "xnm").unwrap();
        let _ = self.builder.build_conditional_branch(more, scanb, pump);
        self.builder.position_at_end(scanb);
        let hj = self.builder.build_load(i64t, unsafe { self.builder.build_gep(i64t, hp, &[j], "xnhj") }.unwrap(), "xnh2").unwrap().into_int_value();
        let eq = self.builder.build_int_compare(IntPredicate::EQ, hj, hwnd, "xne").unwrap();
        let _ = self.builder.build_conditional_branch(eq, found, scann);
        self.builder.position_at_end(found);
        let t = self.builder.build_load(i32t, unsafe { self.builder.build_gep(i32t, tp, &[j], "xnt") }.unwrap(), "xnt2").unwrap().into_int_value();
        let c = self.builder.build_load(i32t, unsafe { self.builder.build_gep(i32t, cp, &[j], "xnc2") }.unwrap(), "xnc3").unwrap().into_int_value();
        // 移除：尾元素补到 j 位（对标解释器 q.remove(i)）
        let last = self.builder.build_int_sub(count, i64t.const_int(1, false), "xnla").unwrap();
        let islast = self.builder.build_int_compare(IntPredicate::EQ, j, last, "xnlq").unwrap();
        let mv = self.ctx.append_basic_block(f, "xnmv");
        let mvend = self.ctx.append_basic_block(f, "xnme");
        let _ = self.builder.build_conditional_branch(islast, mvend, mv);
        self.builder.position_at_end(mv);
        let _ = self.builder.build_store(unsafe { self.builder.build_gep(i64t, hp, &[j], "xnmh") }.unwrap(), self.builder.build_load(i64t, unsafe { self.builder.build_gep(i64t, hp, &[last], "xnmh2") }.unwrap(), "xnmh3").unwrap());
        let _ = self.builder.build_store(unsafe { self.builder.build_gep(i32t, tp, &[j], "xnmt") }.unwrap(), self.builder.build_load(i32t, unsafe { self.builder.build_gep(i32t, tp, &[last], "xnmt2") }.unwrap(), "xnmt3").unwrap());
        let _ = self.builder.build_store(unsafe { self.builder.build_gep(i32t, cp, &[j], "xnmc") }.unwrap(), self.builder.build_load(i32t, unsafe { self.builder.build_gep(i32t, cp, &[last], "xnmc2") }.unwrap(), "xnmc3").unwrap());
        let _ = self.builder.build_unconditional_branch(mvend);
        self.builder.position_at_end(mvend);
        let _ = self.builder.build_store(evn, last);
        let t64 = self.builder.build_int_s_extend(t, i64t, "xnt6").unwrap();
        let c64 = self.builder.build_int_s_extend(c, i64t, "xnc6").unwrap();
        let packed = self.builder.build_or(self.builder.build_left_shift(t64, i64t.const_int(32, false), "xnsl").unwrap(), self.builder.build_and(c64, i64t.const_int(0xFFFF, false), "xnsl2").unwrap(), "xnpk").unwrap();
        let _ = self.builder.build_return(Some(&packed));
        self.builder.position_at_end(scann);
        let _ = self.builder.build_store(jp, self.builder.build_int_add(j, i64t.const_int(1, false), "xnj3").unwrap());
        let _ = self.builder.build_unconditional_branch(scanh);
        self.builder.position_at_end(pump);
        let r = self.builder.build_call(self.ext("GetMessageW"), &[msg.into(), i8pt.const_null().into(), i32t.const_int(0, false).into(), i32t.const_int(0, false).into()], "xngm").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
        let hasmsg = self.builder.build_int_compare(IntPredicate::SGT, r, i32t.const_int(0, false), "xnhr").unwrap();
        let disp = self.ctx.append_basic_block(f, "xnd");
        let _ = self.builder.build_conditional_branch(hasmsg, disp, loopb);
        self.builder.position_at_end(disp);
        let _ = self.builder.build_call(self.ext("TranslateMessage"), &[msg.into()], "xntm");
        let _ = self.builder.build_call(self.ext("DispatchMessageW"), &[msg.into()], "xndm");
        let _ = self.builder.build_unconditional_branch(loopb);
        self.builder.position_at_end(cur_bb);
        f
    }

    // win_create(title, w, h) -> 主窗口句柄（对标解释器 win_create：注册类 + CreateWindowExW，回调走 ensure_wndproc）
    fn gen_win_create(&mut self, slot: PointerValue<'ctx>, args: &[Expr]) -> Result<(), String> {
        let i64t = self.ctx.i64_type();
        let i32t = self.ctx.i32_type();
        let i8pt = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
        let tv = self.gen_expr(&args[0])?;
        let tp = self.load_p(tv);
        let title_w = self.utf8_to_wide(tp);
        let wv = self.gen_expr(&args[1])?;
        let w = self.load_i(wv);
        let hv = self.gen_expr(&args[2])?;
        let h = self.load_i(hv);
        let hinst = self.builder.build_call(self.ext("GetModuleHandleW"), &[i8pt.const_null().into()], "wch").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        // WNDCLASSW（x64 共 72B）：style@0 cbClsExtra@16 cbWndExtra@20，其余指针字段
        let cls = self.builder.build_call(self.malloc, &[i64t.const_int(72, false).into()], "wcc").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let wnp = self.ensure_wndproc();
        let wpp = self.builder.build_pointer_cast(wnp.as_global_value().as_pointer_value(), i8pt, "wcwp").unwrap();
        let store32 = |off: u64| unsafe { self.builder.build_gep(i32t, self.builder.build_pointer_cast(cls, self.ctx.i32_type().ptr_type(inkwell::AddressSpace::from(0)), "wc32").unwrap(), &[i64t.const_int(off, false)], "wcs") }.unwrap();
        let storep = |off: u64| unsafe { self.builder.build_gep(self.ctx.i8_type(), cls, &[i64t.const_int(off, false)], "wcp") }.unwrap();
        let _ = self.builder.build_store(store32(0), i32t.const_int(0, false));
        let _ = self.builder.build_store(storep(8), wpp);
        let _ = self.builder.build_store(store32(4), i32t.const_int(0, false));
        let _ = self.builder.build_store(store32(5), i32t.const_int(0, false));
        // cbClsExtra@16 / cbWndExtra@20 已由上面两个 i32 槽位覆盖；以下均为指针字段（字节偏移 gep）
        let _ = self.builder.build_store(storep(24), hinst);
        let _ = self.builder.build_store(storep(32), i8pt.const_null());
        let _ = self.builder.build_store(storep(40), i8pt.const_null());
        let brush = self.builder.build_call(self.ext("CreateSolidBrush"), &[i32t.const_int(0x00F0F0F0, false).into()], "wcb").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let _ = self.builder.build_store(storep(48), brush);
        let _ = self.builder.build_store(storep(56), i8pt.const_null());
        let clsname = self.global_bytes("X\0L\0a\0n\0g\0W\0i\0n\0\x30\0\0\0".as_bytes(), "wccn");
        let _ = self.builder.build_store(storep(64), clsname);
        let _ = self.builder.build_call(self.ext("RegisterClassW"), &[cls.into()], "wcr");
        let cwuse = i32t.const_int((-2147483648i64) as u64, false);
        let wi32 = self.builder.build_int_truncate(w, i32t, "wcw").unwrap();
        let hi32 = self.builder.build_int_truncate(h, i32t, "wch2").unwrap();
        let hwnd = self.builder.build_call(self.ext("CreateWindowExW"), &[i32t.const_int(0, false).into(), clsname.into(), title_w.into(), i32t.const_int(0x00CF0000, false).into(), cwuse.into(), cwuse.into(), wi32.into(), hi32.into(), i8pt.const_null().into(), i8pt.const_null().into(), hinst.into(), i8pt.const_null().into()], "wchw").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let hi = self.builder.build_ptr_to_int(hwnd, i64t, "wchi").unwrap();
        self.set_int_value(slot, hi);
        Ok(())
    }

    // win_next(hwnd) -> dict {type:"close"/"click", ctrl:N}（对标解释器 win_next，泵在 __xwin_next）
    fn gen_win_next(&mut self, slot: PointerValue<'ctx>, args: &[Expr]) -> Result<(), String> {
        let i64t = self.ctx.i64_type();
        let i8pt = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
        let hv = self.gen_expr(&args[0])?;
        let hwnd = self.load_i(hv);
        let nf = self.ensure_xwin_next();
        let r = self.builder.build_call(nf, &[hwnd.into()], "wnr").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
        let t = self.builder.build_right_shift(r, i64t.const_int(32, false), false, "wnt").unwrap();
        let ctrl = self.builder.build_and(r, i64t.const_int(0xFFFF, false), "wnc").unwrap();
        // dict 容量 4：16B 头 + 4×40B 槽位（对标 Expr::Dict 构造）
        let bytes = i64t.const_int(16 + 40 * 4, false);
        let buf = self.builder.build_call(self.malloc, &[bytes.into()], "wnd").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let db = self.builder.build_pointer_cast(buf, i64t.ptr_type(inkwell::AddressSpace::from(0)), "wndc").unwrap();
        let _ = self.builder.build_store(db, i64t.const_int(0, false));
        let capv = unsafe { self.builder.build_gep(i64t, db, &[i64t.const_int(1, false)], "wndcap") }.unwrap();
        let _ = self.builder.build_store(capv, i64t.const_int(4, false));
        let slots = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[i64t.const_int(16, false)], "wndsp") }.unwrap();
        let kpp = i8pt.ptr_type(inkwell::AddressSpace::from(0)).ptr_type(inkwell::AddressSpace::from(0));
        // type: "close"(1) / "click"(2) 按事件类型选择
        let s1 = self.builder.build_global_string_ptr("close", "wncs").unwrap().as_pointer_value();
        let s2 = self.builder.build_global_string_ptr("click", "wncq").unwrap().as_pointer_value();
        let isclose = self.builder.build_int_compare(IntPredicate::EQ, t, i64t.const_int(1, false), "wnci").unwrap();
        let sp = self.builder.build_select(isclose, s1, s2, "wnsp2").unwrap().into_pointer_value();
        let tslot = self.alloc(self.xval_ty, "wnts");
        self.set_str_ptr(tslot, sp);
        let k1 = self.builder.build_global_string_ptr("type", "wnk1").unwrap();
        let slotp0 = unsafe { self.builder.build_gep(self.ctx.i8_type(), slots, &[i64t.const_int(0, false)], "wnsp0") }.unwrap();
        let _ = self.builder.build_store(self.builder.build_pointer_cast(slotp0, kpp, "wnkp0").unwrap(), k1.as_pointer_value());
        let vp0 = unsafe { self.builder.build_gep(self.ctx.i8_type(), slotp0, &[i64t.const_int(8, false)], "wnvp0") }.unwrap();
        let vx0 = self.builder.build_pointer_cast(vp0, self.xval_ptr(), "wnvx0").unwrap();
        self.copy(vx0, tslot);
        let _ = self.builder.build_store(db, i64t.const_int(1, false));
        let cslot = self.alloc(self.xval_ty, "wncs2");
        self.set_int_value(cslot, ctrl);
        let k2 = self.builder.build_global_string_ptr("ctrl", "wnk2").unwrap();
        let slotp1 = unsafe { self.builder.build_gep(self.ctx.i8_type(), slots, &[i64t.const_int(40, false)], "wnsp1") }.unwrap();
        let _ = self.builder.build_store(self.builder.build_pointer_cast(slotp1, kpp, "wnkp1").unwrap(), k2.as_pointer_value());
        let vp1 = unsafe { self.builder.build_gep(self.ctx.i8_type(), slotp1, &[i64t.const_int(8, false)], "wnvp1") }.unwrap();
        let vx1 = self.builder.build_pointer_cast(vp1, self.xval_ptr(), "wnvx1").unwrap();
        self.copy(vx1, cslot);
        let _ = self.builder.build_store(db, i64t.const_int(2, false));
        self.set_dict(slot, buf);
        Ok(())
    }

    // 生成（一次）qsort 字符串比较器：int cmp(const char** a, const char** b)
    fn ensure_qstrcmp(&mut self) -> inkwell::values::FunctionValue<'ctx> {
        if let Some(f) = self.module.get_function("__qstrcmp") { return f; }
        let cur_bb = self.builder.get_insert_block().unwrap();
        let i8pt = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
        let f = self.module.add_function("__qstrcmp", self.ctx.i32_type().fn_type(&[i8pt.ptr_type(inkwell::AddressSpace::from(0)).into(), i8pt.ptr_type(inkwell::AddressSpace::from(0)).into()], false), None);
        let e = self.ctx.append_basic_block(f, "entry");
        self.builder.position_at_end(e);
        let pa = self.builder.build_load(i8pt, f.get_nth_param(0).unwrap().into_pointer_value(), "qsa").unwrap().into_pointer_value();
        let pb = self.builder.build_load(i8pt, f.get_nth_param(1).unwrap().into_pointer_value(), "qsb").unwrap().into_pointer_value();
        let r = self.builder.build_call(self.strcmp, &[pa.into(), pb.into()], "qsc").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
        let _ = self.builder.build_return(Some(&r));
        self.builder.position_at_end(cur_bb);
        f
    }
    // （一次）生成 WSAStartup 初始化函数 __xnet_wsa：全局标志位保证只调用一次
    fn ensure_wsa(&mut self) -> inkwell::values::FunctionValue<'ctx> {
        if let Some(f) = self.module.get_function("__xnet_wsa") { return f; }
        let i32t = self.ctx.i32_type();
        let i8pt = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
        let cur_bb = self.builder.get_insert_block().unwrap();
        let f = self.module.add_function("__xnet_wsa", self.ctx.void_type().fn_type(&[], false), None);
        if self.module.get_global("xnet_wsa").is_none() {
            let g = self.module.add_global(self.ctx.i64_type(), Some(inkwell::AddressSpace::from(0)), "xnet_wsa");
            g.set_initializer(&self.ctx.i64_type().const_zero());
        }
        let entry = self.ctx.append_basic_block(f, "entry");
        self.builder.position_at_end(entry);
        let g = self.module.get_global("xnet_wsa").unwrap().as_pointer_value();
        let flag = self.builder.build_load(self.ctx.i64_type(), g, "nwfl").unwrap().into_int_value();
        let done = self.ctx.append_basic_block(f, "nwd");
        let init = self.ctx.append_basic_block(f, "nwi");
        let zero = self.builder.build_int_compare(inkwell::IntPredicate::EQ, flag, self.ctx.i64_type().const_int(0, false), "nwz").unwrap();
        let _ = self.builder.build_conditional_branch(zero, init, done);
        self.builder.position_at_end(init);
        // WSADATA x64 共 408B，必须按数组 alloca 足量空间（按指针 alloca 只有 8B，会砸栈）
        let wd = self.builder.build_alloca(self.ctx.i8_type().array_type(412), "nwwd").unwrap();
        let wd8 = self.builder.build_pointer_cast(wd, i8pt, "nwwd2").unwrap();
        let _ = self.builder.build_call(self.ext("WSAStartup"), &[self.ctx.i16_type().const_int(0x0202, false).into(), wd8.into()], "nww");
        let _ = self.builder.build_store(g, self.ctx.i64_type().const_int(1, false));
        let _ = self.builder.build_unconditional_branch(done);
        self.builder.position_at_end(done);
        let _ = self.builder.build_return(None);
        self.builder.position_at_end(cur_bb);
        f
    }
    // _popen 读循环：执行 ANSI 命令并捕获全部输出（NUL 结尾堆缓冲）
    fn popen_read(&mut self, cmdp: PointerValue<'ctx>) -> PointerValue<'ctx> {
        let i64t = self.ctx.i64_type();
        let i8pt = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
        let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
        let pf = self.builder.build_call(self.ext("_popen"), &[cmdp.into(), self.builder.build_global_string_ptr("r", "pr").unwrap().as_pointer_value().into()], "pop").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let isnul = self.builder.build_is_null(pf, "pn").unwrap();
        let nb = self.ctx.append_basic_block(f, "prn");
        let lb = self.ctx.append_basic_block(f, "prl");
        let xb = self.ctx.append_basic_block(f, "prx");
        let _ = self.builder.build_conditional_branch(isnul, nb, lb);
        let emp;
        self.builder.position_at_end(nb);
        {
            emp = self.builder.build_call(self.malloc, &[i64t.const_int(1, false).into()], "pre").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
            let _ = self.builder.build_store(emp, self.ctx.i8_type().const_int(0, false));
            let _ = self.builder.build_unconditional_branch(xb);
        }
        self.builder.position_at_end(lb);
        // fread 会阻塞读满请求字节或 EOF，1MB 缓冲单次读取即可（对标 os::exec 合并 stdout+stderr）
        let buf = self.builder.build_call(self.malloc, &[i64t.const_int(1 << 20, false).into()], "prb").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let n = self.builder.build_call(self.ext("fread"), &[buf.into(), i64t.const_int(1, false).into(), i64t.const_int(1 << 20, false).into(), pf.into()], "prn2").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
        let endp = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[n], "prx2") }.unwrap();
        let _ = self.builder.build_store(endp, self.ctx.i8_type().const_int(0, false));
        let _ = self.builder.build_call(self.ext("_pclose"), &[pf.into()], "prpc");
        let _ = self.builder.build_unconditional_branch(xb);
        // 归并块：phi 合并两路缓冲（nb 空串 / lb 读满）
        self.builder.position_at_end(xb);
        let res = self.builder.build_phi(i8pt, "prr").unwrap();
        res.add_incoming(&[(&buf, lb), (&emp, nb)]);
        res.as_basic_value().into_pointer_value()
    }

    // CreateProcessW 管道执行：CREATE_NO_WINDOW 给子进程独立隐藏控制台（_popen 共享父控制台，
    // 对话框 shell 扩展直写 CONOUT$ 的 Qt/log4cplus 等噪音会打到宿主控制台）；stdout/stderr
    // 共用同一写端句柄合并（无需 2>&1），返回 NUL 结尾堆缓冲
    fn gen_exec_piped(&mut self, cmdp: PointerValue<'ctx>) -> PointerValue<'ctx> {
        let i64t = self.ctx.i64_type();
        let i32t = self.ctx.i32_type();
        let i8pt = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
        let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
        // 可写命令行缓冲："cmd.exe /C " + cmd + \0（CreateProcessW 要求可修改的命令行）
        let cl = self.builder.build_call(self.strlen, &[cmdp.into()], "pcl").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
        let cmdline = self.builder.build_call(self.malloc, &[self.builder.build_int_add(cl, i64t.const_int(32, false), "pcc").unwrap().into()], "pcm").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let pre = self.builder.build_global_string_ptr("cmd.exe /C ", "pcp").unwrap().as_pointer_value();
        let _ = self.builder.build_call(self.memcpy, &[cmdline.into(), pre.into(), i64t.const_int(11, false).into()], "pcp2");
        let dst = unsafe { self.builder.build_gep(self.ctx.i8_type(), cmdline, &[i64t.const_int(11, false)], "pcd") }.unwrap();
        let _ = self.builder.build_call(self.memcpy, &[dst.into(), cmdp.into(), cl.into()], "pcm2");
        let nd = unsafe { self.builder.build_gep(self.ctx.i8_type(), cmdline, &[self.builder.build_int_add(i64t.const_int(11, false), cl, "pcn").unwrap()], "pcn2") }.unwrap();
        let _ = self.builder.build_store(nd, self.ctx.i8_type().const_int(0, false));
        // SECURITY_ATTRIBUTES{24, NULL, TRUE}——必须清零：lpSecurityDescriptor@8 为 NULL
        let sa = self.builder.build_call(self.ext("calloc"), &[i64t.const_int(24, false).into(), i64t.const_int(1, false).into()], "psa").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let sa32 = self.builder.build_pointer_cast(sa, i32t.ptr_type(inkwell::AddressSpace::from(0)), "psa32").unwrap();
        let _ = self.builder.build_store(sa32, i32t.const_int(24, false));
        let _ = self.builder.build_store(unsafe { self.builder.build_gep(i32t, sa32, &[i64t.const_int(4, false)], "psai") }.unwrap(), i32t.const_int(1, false));
        // 匿名管道 + 写端可继承
        let rdv = self.alloc(i8pt, "prd");
        let _ = self.builder.build_store(rdv, i8pt.const_null());
        let wrv = self.alloc(i8pt, "pwr");
        let _ = self.builder.build_store(wrv, i8pt.const_null());
        let _ = self.builder.build_call(self.ext("CreatePipe"), &[self.builder.build_pointer_cast(rdv, i8pt, "prd2").unwrap().into(), self.builder.build_pointer_cast(wrv, i8pt, "pwr2").unwrap().into(), sa.into(), i32t.const_int(0, false).into()], "pcpipe");
        let _ = self.builder.build_call(self.ext("SetHandleInformation"), &[self.builder.build_load(i8pt, wrv, "pwrl").unwrap().into(), i32t.const_int(1, false).into(), i32t.const_int(1, false).into()], "pcshi");
        // STARTUPINFOW 104B 清零：cb=104@0，dwFlags=STARTF_USESTDHANDLES@60，hStdOutput=hStdError=写端@88/96
        let si = self.builder.build_call(self.ext("calloc"), &[i64t.const_int(104, false).into(), i64t.const_int(1, false).into()], "pcsi").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let _ = self.builder.build_store(self.builder.build_pointer_cast(si, i32t.ptr_type(inkwell::AddressSpace::from(0)), "pcsi32").unwrap(), i32t.const_int(104, false));
        let _ = self.builder.build_store(unsafe { self.builder.build_gep(i32t, self.builder.build_pointer_cast(si, i32t.ptr_type(inkwell::AddressSpace::from(0)), "pcsi32b").unwrap(), &[i64t.const_int(15, false)], "pcsf") }.unwrap(), i32t.const_int(0x100, false));
        let wr = self.builder.build_load(i8pt, wrv, "pwrl2").unwrap();
        let _ = self.builder.build_store(unsafe { self.builder.build_gep(self.ctx.i8_type(), si, &[i64t.const_int(88, false)], "pcso") }.unwrap(), wr);
        let _ = self.builder.build_store(unsafe { self.builder.build_gep(self.ctx.i8_type(), si, &[i64t.const_int(96, false)], "pcse") }.unwrap(), wr);
        // PROCESS_INFORMATION 24B 清零
        let pi = self.builder.build_call(self.ext("calloc"), &[i64t.const_int(24, false).into(), i64t.const_int(1, false).into()], "pcpi").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let ok = self.builder.build_call(self.ext("CreateProcessA"), &[i8pt.const_null().into(), cmdline.into(), i8pt.const_null().into(), i8pt.const_null().into(), i32t.const_int(1, false).into(), i32t.const_int(0x08000000, false).into(), i8pt.const_null().into(), i8pt.const_null().into(), si.into(), pi.into()], "pccp").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
        let pre_bb = self.builder.get_insert_block().unwrap();
        // 父进程必须先关写端，否则 ReadFile 永不 EOF
        let _ = self.builder.build_call(self.ext("CloseHandle"), &[wr.into()], "pcch");
        // 失败分支：返回空串
        let emp = self.builder.build_call(self.malloc, &[i64t.const_int(1, false).into()], "pce").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let _ = self.builder.build_store(emp, self.ctx.i8_type().const_int(0, false));
        // 读循环：1MB 缓冲，ReadFile 至 EOF
        let buf = self.builder.build_call(self.malloc, &[i64t.const_int(1 << 20, false).into()], "pcb").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
        let total = self.alloc(i64t, "ptt");
        let _ = self.builder.build_store(total, i64t.const_int(0, false));
        let got = self.alloc(i32t, "pgt");
        let rd = self.builder.build_load(i8pt, rdv, "prdl").unwrap();
        let lb = self.ctx.append_basic_block(f, "pel");
        let dn = self.ctx.append_basic_block(f, "ped");
        let _ = self.builder.build_conditional_branch(self.builder.build_int_compare(IntPredicate::EQ, ok, i32t.const_int(0, false), "pcok").unwrap(), dn, lb);
        self.builder.position_at_end(lb);
        let t = self.builder.build_load(i64t, total, "ptl").unwrap().into_int_value();
        let at = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[t], "pba") }.unwrap();
        let _ = self.builder.build_call(self.ext("ReadFile"), &[rd.into(), at.into(), i32t.const_int(65536, false).into(), self.builder.build_pointer_cast(got, i8pt, "pgt2").unwrap().into(), i8pt.const_null().into()], "pcrf");
        let g = self.builder.build_load(i32t, got, "pgl").unwrap().into_int_value();
        let gz = self.builder.build_int_z_extend(g, i64t, "pgz").unwrap();
        let eof = self.builder.build_int_compare(IntPredicate::EQ, g, i32t.const_int(0, false), "pge").unwrap();
        let t2 = self.builder.build_int_add(t, gz, "pt2").unwrap();
        let full = self.builder.build_int_compare(IntPredicate::SGE, t2, i64t.const_int((1 << 20) - 1, false), "pgf").unwrap();
        let nx = self.ctx.append_basic_block(f, "pen");
        let _ = self.builder.build_conditional_branch(self.builder.build_or(eof, full, "pgo").unwrap(), dn, nx);
        self.builder.position_at_end(nx);
        let _ = self.builder.build_store(total, t2);
        let _ = self.builder.build_unconditional_branch(lb);
        // 归并：phi 合并 失败空串（pre_bb 直达）/ 读满 buf（lb 退出）；total 终值同步
        self.builder.position_at_end(dn);
        let tf = self.builder.build_phi(i64t, "ptf").unwrap();
        tf.add_incoming(&[(&t2, lb), (&i64t.const_int(0, false), pre_bb)]);
        let res = self.builder.build_phi(i8pt, "per").unwrap();
        res.add_incoming(&[(&buf, lb), (&emp, pre_bb)]);
        let endp = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[tf.as_basic_value().into_int_value()], "pee") }.unwrap();
        let _ = self.builder.build_store(endp, self.ctx.i8_type().const_int(0, false));
        let _ = self.builder.build_call(self.ext("CloseHandle"), &[rd.into()], "pcrh");
        // PROCESS_INFORMATION：hProcess@0 hThread@8
        let hp = self.builder.build_load(i8pt, pi, "pchp").unwrap();
        let _ = self.builder.build_call(self.ext("CloseHandle"), &[hp.into()], "pcch2");
        let ht = self.builder.build_load(i8pt, unsafe { self.builder.build_gep(self.ctx.i8_type(), pi, &[i64t.const_int(8, false)], "pcpt") }.unwrap(), "pchtl").unwrap();
        let _ = self.builder.build_call(self.ext("CloseHandle"), &[ht.into()], "pcch3");
        res.as_basic_value().into_pointer_value()
    }

    fn gen_lib_func(&mut self, slot: PointerValue<'ctx>, name: &str, args: &[Expr]) -> Result<(), String> {
        let i64t = self.ctx.i64_type();
        let i32t = self.ctx.i32_type();
        let i8pt = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
        let c0 = i32t.const_int(0, false);
        let cm1 = i32t.const_int((-1i64) as u64, false);
        match name {
            // ===== dl_*：Windows 动态库加载（对标 lib.rs dl_*）=====
            "dl_open" => {
                let ev = self.gen_expr(&args[0])?;
                let s = self.load_p(ev);
                let w = self.utf8_to_wide(s);
                let h = self.builder.build_call(self.ext("LoadLibraryW"), &[w.into()], "dlh").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let hi = self.builder.build_ptr_to_int(h, i64t, "dlhi").unwrap();
                let _ = self.builder.build_store(self.gep(slot, 0), c0);
                let _ = self.builder.build_store(self.gep(slot, 1), hi);
            }
            "dl_sym" => {
                let hv = self.gen_expr(&args[0])?;
                let hptr = self.builder.build_int_to_ptr(self.load_i(hv), self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), "dlhp").unwrap();
                let nv = self.gen_expr(&args[1])?;
                let np = self.load_p(nv);
                let a = self.builder.build_call(self.ext("GetProcAddress"), &[hptr.into(), np.into()], "dla").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let ai = self.builder.build_ptr_to_int(a, i64t, "dlai").unwrap();
                let _ = self.builder.build_store(self.gep(slot, 0), c0);
                let _ = self.builder.build_store(self.gep(slot, 1), ai);
            }
            "dl_call" => {
                self.gen_dl_call(slot, &args[0], &args[1])?;
            }
            "dl_cstr" => {
                let pv = self.gen_expr(&args[0])?;
                let pi = self.load_i(pv);
                let p = self.builder.build_int_to_ptr(pi, self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), "dlcp").unwrap();
                self.set_str_ptr(slot, p);
            }
            "dl_str" => {
                let ev = self.gen_expr(&args[0])?;
                let sp = self.load_p(ev);
                let l = self.builder.build_call(self.strlen, &[sp.into()], "dll").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let l1 = self.builder.build_int_add(l, i64t.const_int(1, false), "dll1").unwrap();
                let buf = self.builder.build_call(self.malloc, &[l1.into()], "dlb").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let _ = self.builder.build_call(self.memcpy, &[buf.into(), sp.into(), l1.into()], "dlm");
                let bi = self.builder.build_ptr_to_int(buf, i64t, "dlbi").unwrap();
                let _ = self.builder.build_store(self.gep(slot, 0), c0);
                let _ = self.builder.build_store(self.gep(slot, 1), bi);
            }
            "dl_free" => {
                let pv = self.gen_expr(&args[0])?;
                let p = self.builder.build_int_to_ptr(self.load_i(pv), self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0)), "dlfp").unwrap();
                let _ = self.builder.build_call(self.ext("free"), &[p.into()], "dlfr");
                self.set_bool(slot, true);
            }
            "dl_wstr" => {
                let ev = self.gen_expr(&args[0])?;
                let sp = self.load_p(ev);
                let w = self.utf8_to_wide(sp);
                let wi = self.builder.build_ptr_to_int(w, i64t, "dlwi").unwrap();
                let _ = self.builder.build_store(self.gep(slot, 0), c0);
                let _ = self.builder.build_store(self.gep(slot, 1), wi);
            }
            "dl_wcstr" => {
                let pv = self.gen_expr(&args[0])?;
                let w = self.builder.build_int_to_ptr(self.load_i(pv), self.ctx.i16_type().ptr_type(inkwell::AddressSpace::from(0)), "dlwp").unwrap();
                let u = self.wide_to_utf8(w);
                self.set_str_ptr(slot, u);
            }
            "dl_wfree" => {
                self.set_bool(slot, true);
            }
            // ===== os::*：系统/文件/路径（对标 lib.rs register_os_funcs）=====
            "os::getcwd" => {
                let n = self.builder.build_call(self.ext("GetCurrentDirectoryW"), &[i32t.const_int(0, false).into(), self.null_ptr().into()], "cn").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let nb = self.builder.build_int_z_extend(n, i64t, "cnx").unwrap();
                let bytes = self.builder.build_int_mul(nb, i64t.const_int(2, false), "cnb").unwrap();
                let buf = self.builder.build_call(self.malloc, &[bytes.into()], "cnb2").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let buf16 = self.builder.build_pointer_cast(buf, self.ctx.i16_type().ptr_type(inkwell::AddressSpace::from(0)), "cnb3").unwrap();
                let _ = self.builder.build_call(self.ext("GetCurrentDirectoryW"), &[n.into(), buf16.into()], "cng").unwrap();
                let u = self.wide_to_utf8(buf16);
                self.set_str_ptr(slot, u);
            }
            "os::chdir" => {
                let ev = self.gen_expr(&args[0])?;
                let w = self.utf8_to_wide(self.load_p(ev));
                let r = self.builder.build_call(self.ext("SetCurrentDirectoryW"), &[w.into()], "cdr").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let ok = self.builder.build_int_compare(IntPredicate::EQ, r, c0, "cdok").unwrap();
                let v = self.builder.build_select(ok, i64t.const_int(0, false), i64t.const_int((-1i64) as u64, false), "cdv").unwrap().into_int_value();
                self.set_i64_rt(slot, v);
            }
            "os::mkdir" => {
                let ev = self.gen_expr(&args[0])?;
                let w = self.utf8_to_wide(self.load_p(ev));
                let r = self.builder.build_call(self.ext("CreateDirectoryW"), &[w.into(), self.null_ptr().into()], "mdr").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let ok = self.builder.build_int_compare(IntPredicate::NE, r, c0, "mdok").unwrap();
                let v = self.builder.build_select(ok, i64t.const_int(0, false), i64t.const_int((-1i64) as u64, false), "mdv").unwrap().into_int_value();
                self.set_i64_rt(slot, v);
            }
            "os::mkdirs" => {
                // 递归创建：扫描宽路径每个分隔符，逐段前缀 CreateDirectoryW（已存在会失败但忽略）
                let ev = self.gen_expr(&args[0])?;
                let w = self.utf8_to_wide(self.load_p(ev));
                let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let i16t = self.ctx.i16_type();
                let cdf = self.ext("CreateDirectoryW");
                let head = self.ctx.append_basic_block(f, "mdsh");
                let body = self.ctx.append_basic_block(f, "mdsb");
                let done = self.ctx.append_basic_block(f, "mdsd");
                let idx = self.builder.build_phi(i64t, "mdsi").unwrap();
                let one = i64t.const_int(1, false);
                idx.add_incoming(&[(&one, self.builder.get_insert_block().unwrap())]);
                let _ = self.builder.build_unconditional_branch(head);
                self.builder.position_at_end(head);
                let c = self.builder.build_load(i16t, unsafe { self.builder.build_gep(i16t, w, &[idx.as_basic_value().into_int_value()], "mdsc") }.unwrap(), "mdsch").unwrap().into_int_value();
                let issep = self.builder.build_int_compare(IntPredicate::EQ, c, i16t.const_int(92, false), "mdsbs").unwrap();
                let issep2 = self.builder.build_int_compare(IntPredicate::EQ, c, i16t.const_int(47, false), "mdsbs2").unwrap();
                let anysep = self.builder.build_or(issep, issep2, "or_os").unwrap();
                let atnul = self.builder.build_int_compare(IntPredicate::EQ, c, i16t.const_int(0, false), "mdsn").unwrap();
                let _ = self.builder.build_conditional_branch(atnul, done, body);
                self.builder.position_at_end(body);
                {
                    let cutbb = self.ctx.append_basic_block(f, "mdscut");
                    let cont = self.ctx.append_basic_block(f, "mdsct");
                    let _ = self.builder.build_conditional_branch(anysep, cutbb, cont);
                    self.builder.position_at_end(cutbb);
                    let saved = c;
                    let _ = self.builder.build_store(unsafe { self.builder.build_gep(i16t, w, &[idx.as_basic_value().into_int_value()], "mdsp") }.unwrap(), i16t.const_int(0, false));
                    let _ = self.builder.build_call(cdf, &[w.into(), self.null_ptr().into()], "mdsc2").unwrap();
                    let _ = self.builder.build_store(unsafe { self.builder.build_gep(i16t, w, &[idx.as_basic_value().into_int_value()], "mdsp2") }.unwrap(), saved);
                    let _ = self.builder.build_unconditional_branch(cont);
                    self.builder.position_at_end(cont);
                    let ni = self.builder.build_int_add(idx.as_basic_value().into_int_value(), one, "mdsn2").unwrap();
                    idx.add_incoming(&[(&ni, cont)]);
                    let _ = self.builder.build_unconditional_branch(head);
                }
                self.builder.position_at_end(done);
                let _ = self.builder.build_call(cdf, &[w.into(), self.null_ptr().into()], "mdsf").unwrap();
                self.set_i64_rt(slot, i64t.const_int(0, false));
            }
            "os::rmdir" => {
                let ev = self.gen_expr(&args[0])?;
                let w = self.utf8_to_wide(self.load_p(ev));
                let r = self.builder.build_call(self.ext("RemoveDirectoryW"), &[w.into()], "rdr").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let ok = self.builder.build_int_compare(IntPredicate::NE, r, c0, "rdok").unwrap();
                let v = self.builder.build_select(ok, i64t.const_int(0, false), i64t.const_int((-1i64) as u64, false), "rdv").unwrap().into_int_value();
                self.set_i64_rt(slot, v);
            }
            "os::remove" => {
                let ev = self.gen_expr(&args[0])?;
                let w = self.utf8_to_wide(self.load_p(ev));
                let r = self.builder.build_call(self.ext("DeleteFileW"), &[w.into()], "dfr").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let ok = self.builder.build_int_compare(IntPredicate::NE, r, c0, "dfok").unwrap();
                let v = self.builder.build_select(ok, i64t.const_int(0, false), i64t.const_int((-1i64) as u64, false), "dfv").unwrap().into_int_value();
                self.set_i64_rt(slot, v);
            }
            "os::rename" => {
                let e1 = self.gen_expr(&args[0])?;
                let w1 = self.utf8_to_wide(self.load_p(e1));
                let e2 = self.gen_expr(&args[1])?;
                let w2 = self.utf8_to_wide(self.load_p(e2));
                let r = self.builder.build_call(self.ext("MoveFileW"), &[w1.into(), w2.into()], "mvr").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let ok = self.builder.build_int_compare(IntPredicate::NE, r, c0, "mvok").unwrap();
                let v = self.builder.build_select(ok, i64t.const_int(0, false), i64t.const_int((-1i64) as u64, false), "mvv").unwrap().into_int_value();
                self.set_i64_rt(slot, v);
            }
            "os::exists" => {
                let ev = self.gen_expr(&args[0])?;
                let w = self.utf8_to_wide(self.load_p(ev));
                let a = self.builder.build_call(self.ext("GetFileAttributesW"), &[w.into()], "exa").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let inv = self.builder.build_int_compare(IntPredicate::EQ, a, cm1, "exi").unwrap();
                let b = self.builder.build_not(inv, "exn").unwrap();
                self.set_bool_rt(slot, b);
            }
            "os::isdir" => {
                let ev = self.gen_expr(&args[0])?;
                let w = self.utf8_to_wide(self.load_p(ev));
                let a = self.builder.build_call(self.ext("GetFileAttributesW"), &[w.into()], "ida").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let inv = self.builder.build_int_compare(IntPredicate::EQ, a, cm1, "idi").unwrap();
                let dirbit = self.builder.build_and(a, i32t.const_int(0x10, false), "idd").unwrap();
                let isd = self.builder.build_int_compare(IntPredicate::EQ, dirbit, i32t.const_int(0x10, false), "ide").unwrap();
                let b = self.builder.build_select(inv, self.ctx.bool_type().const_int(0, false), isd, "idr").unwrap().into_int_value();
                self.set_bool_rt(slot, b);
            }
            "os::isfile" => {
                let ev = self.gen_expr(&args[0])?;
                let w = self.utf8_to_wide(self.load_p(ev));
                let a = self.builder.build_call(self.ext("GetFileAttributesW"), &[w.into()], "ifa").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let inv = self.builder.build_int_compare(IntPredicate::EQ, a, cm1, "ifi").unwrap();
                let dirbit = self.builder.build_and(a, i32t.const_int(0x10, false), "ifd").unwrap();
                let isf = self.builder.build_int_compare(IntPredicate::EQ, dirbit, i32t.const_int(0, false), "ife").unwrap();
                let b = self.builder.build_select(inv, self.ctx.bool_type().const_int(0, false), isf, "ifr").unwrap().into_int_value();
                self.set_bool_rt(slot, b);
            }
            "os::filesize" => {
                // WIN32_FILE_ATTRIBUTE_DATA：9×i32（36B），nFileSizeHigh@28、Low@32
                let ev = self.gen_expr(&args[0])?;
                let w = self.utf8_to_wide(self.load_p(ev));
                let fdt = i32t.array_type(9);
                let data = self.alloc(fdt, "fsd");
                let _ = self.builder.build_call(self.ext("GetFileAttributesExW"), &[w.into(), i32t.const_int(0, false).into(), data.into()], "fsc").unwrap();
                let hi = self.builder.build_load(i32t, unsafe { self.builder.build_gep(fdt, data, &[i64t.const_int(0, false), i64t.const_int(7, false)], "fsh") }.unwrap(), "fsh2").unwrap().into_int_value();
                let lo = self.builder.build_load(i32t, unsafe { self.builder.build_gep(fdt, data, &[i64t.const_int(0, false), i64t.const_int(8, false)], "fsl") }.unwrap(), "fsl2").unwrap().into_int_value();
                let hi64 = self.builder.build_int_z_extend(hi, i64t, "fsh3").unwrap();
                let lo64 = self.builder.build_int_z_extend(lo, i64t, "fsl3").unwrap();
                let shifted = self.builder.build_left_shift(hi64, i64t.const_int(32, false), "fss").unwrap();
                let sz = self.builder.build_or(shifted, lo64, "or_os").unwrap();
                self.set_i64_rt(slot, sz);
            }
            "os::getenv" => {
                let ev = self.gen_expr(&args[0])?;
                let wn = self.utf8_to_wide(self.load_p(ev));
                let gev = self.ext("GetEnvironmentVariableW");
                let n = self.builder.build_call(gev, &[wn.into(), self.null_ptr().into(), i32t.const_int(0, false).into()], "gvn").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let eb = self.ctx.append_basic_block(f, "gve");
                let vb = self.ctx.append_basic_block(f, "gvv");
                let mb = self.ctx.append_basic_block(f, "gvm");
                let has = self.builder.build_int_compare(IntPredicate::NE, n, i32t.const_int(0, false), "gvh").unwrap();
                let _ = self.builder.build_conditional_branch(has, vb, eb);
                self.builder.position_at_end(eb);
                self.set_str(slot, "");
                let _ = self.builder.build_unconditional_branch(mb);
                self.builder.position_at_end(vb);
                {
                    let nb = self.builder.build_int_z_extend(n, i64t, "gvx").unwrap();
                    let bytes = self.builder.build_int_mul(nb, i64t.const_int(2, false), "gvb").unwrap();
                    let buf = self.builder.build_call(self.malloc, &[bytes.into()], "gvb2").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                    let buf16 = self.builder.build_pointer_cast(buf, self.ctx.i16_type().ptr_type(inkwell::AddressSpace::from(0)), "gvb3").unwrap();
                    let _ = self.builder.build_call(gev, &[wn.into(), buf16.into(), n.into()], "gvg").unwrap();
                    let u = self.wide_to_utf8(buf16);
                    self.set_str_ptr(slot, u);
                    let _ = self.builder.build_unconditional_branch(mb);
                }
                self.builder.position_at_end(mb);
            }
            "os::setenv" => {
                let e1 = self.gen_expr(&args[0])?;
                let wn = self.utf8_to_wide(self.load_p(e1));
                let e2 = self.gen_expr(&args[1])?;
                let wv = self.utf8_to_wide(self.load_p(e2));
                let _ = self.builder.build_call(self.ext("SetEnvironmentVariableW"), &[wn.into(), wv.into()], "svr").unwrap();
                self.set_i64_rt(slot, i64t.const_int(0, false));
            }
            "os::unsetenv" => {
                let e1 = self.gen_expr(&args[0])?;
                let wn = self.utf8_to_wide(self.load_p(e1));
                let _ = self.builder.build_call(self.ext("SetEnvironmentVariableW"), &[wn.into(), self.null_ptr().into()], "uvr").unwrap();
                self.set_i64_rt(slot, i64t.const_int(0, false));
            }
            "os::sep" => {
                self.set_str(slot, "\\");
            }
            "os::name" => {
                self.set_str(slot, "windows");
            }
            "os::home" => {
                // CRT getenv（ASCII 变量名），USERPROFILE 优先回退 HOME
                let getenv = self.ext("getenv");
                let p1 = self.builder.build_call(getenv, &[self.builder.build_global_string_ptr("USERPROFILE", "hp1").unwrap().as_pointer_value().into()], "hp").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let p2 = self.builder.build_call(getenv, &[self.builder.build_global_string_ptr("HOME", "hp2").unwrap().as_pointer_value().into()], "hp3").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let has1 = self.builder.build_is_not_null(p1, "hh1").unwrap();
                let sel = self.builder.build_select(has1, p1, p2, "hs").unwrap().into_pointer_value();
                let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let hb = self.ctx.append_basic_block(f, "hok");
                let eb = self.ctx.append_basic_block(f, "herr");
                let mb = self.ctx.append_basic_block(f, "hmb");
                let has = self.builder.build_is_not_null(sel, "hh").unwrap();
                let _ = self.builder.build_conditional_branch(has, hb, eb);
                self.builder.position_at_end(hb);
                self.set_str_ptr(slot, sel);
                let _ = self.builder.build_unconditional_branch(mb);
                self.builder.position_at_end(eb);
                self.set_str(slot, "");
                let _ = self.builder.build_unconditional_branch(mb);
                self.builder.position_at_end(mb);
            }
            "os::system" => {
                let ev = self.gen_expr(&args[0])?;
                let cmd = self.load_p(ev);
                let r = self.builder.build_call(self.ext("system"), &[cmd.into()], "sysr").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let r64 = self.builder.build_int_s_extend(r, i64t, "sysx").unwrap();
                self.set_i64_rt(slot, r64);
            }
            "os::abspath" => {
                let ev = self.gen_expr(&args[0])?;
                let w = self.utf8_to_wide(self.load_p(ev));
                let gpn = self.ext("GetFullPathNameW");
                let n = self.builder.build_call(gpn, &[w.into(), i32t.const_int(0, false).into(), self.null_ptr().into(), self.null_ptr().into()], "apn").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let nb = self.builder.build_int_z_extend(n, i64t, "apx").unwrap();
                let bytes = self.builder.build_int_mul(nb, i64t.const_int(2, false), "apb").unwrap();
                let buf = self.builder.build_call(self.malloc, &[bytes.into()], "apb2").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let buf16 = self.builder.build_pointer_cast(buf, self.ctx.i16_type().ptr_type(inkwell::AddressSpace::from(0)), "apb3").unwrap();
                let _ = self.builder.build_call(gpn, &[w.into(), n.into(), buf16.into(), self.null_ptr().into()], "apg").unwrap();
                let u = self.wide_to_utf8(buf16);
                self.set_str_ptr(slot, u);
            }
            "os::join" => {
                // 可变参数用 "\\" 连接（编译期循环展开）
                let mut parts: Vec<(PointerValue<'ctx>, IntValue<'ctx>)> = Vec::new();
                let mut total = i64t.const_int(0, false);
                for a in args {
                    let ev = self.gen_expr(a)?;
                    let sp = self.load_p(ev);
                    let l = self.builder.build_call(self.strlen, &[sp.into()], "jl").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                    total = self.builder.build_int_add(total, l, "jt").unwrap();
                    parts.push((sp, l));
                }
                let seps = i64t.const_int((parts.len().max(1) - 1) as u64, false);
                total = self.builder.build_int_add(total, seps, "jt2").unwrap();
                total = self.builder.build_int_add(total, i64t.const_int(1, false), "jt3").unwrap();
                let buf = self.builder.build_call(self.malloc, &[total.into()], "jb").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let mut off: IntValue<'ctx> = i64t.const_int(0, false);
                let np = parts.len();
                for (i, (sp, l)) in parts.iter().enumerate() {
                    let dst = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[off], "jod") }.unwrap();
                    let _ = self.builder.build_call(self.memcpy, &[dst.into(), (*sp).into(), (*l).into()], "jm");
                    off = self.builder.build_int_add(off, *l, "jo").unwrap();
                    if i + 1 < np {
                        let sep = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[off], "jos") }.unwrap();
                        let _ = self.builder.build_store(sep, self.ctx.i8_type().const_int(92, false));
                        off = self.builder.build_int_add(off, i64t.const_int(1, false), "jos2").unwrap();
                    }
                }
                let endp = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[off], "je") }.unwrap();
                let _ = self.builder.build_store(endp, self.ctx.i8_type().const_int(0, false));
                self.set_str_ptr(slot, buf);
            }
            "os::exec" => {
                // _popen 捕获 stdout+stderr（ANSI）。IR 修复后实测 "2>&1" 可用（此前
                // 「无法复制此句柄」实为 popen_read 缺终结符的坏 IR 所致），对齐解释器合并语义
                let ev = self.gen_expr(&args[0])?;
                let cmd = self.load_p(ev);
                let l = self.builder.build_call(self.strlen, &[cmd.into()], "exl").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let buf = self.builder.build_call(self.malloc, &[self.builder.build_int_add(l, i64t.const_int(6, false), "exb").unwrap().into()], "exb2").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let _ = self.builder.build_call(self.memcpy, &[buf.into(), cmd.into(), l.into()], "exm");
                let suffix = " 2>&1";
                for (k, ch) in suffix.bytes().chain(std::iter::once(0)).enumerate() {
                    let p = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[self.builder.build_int_add(l, i64t.const_int(k as u64, false), "exs").unwrap()], "exp") }.unwrap();
                    let _ = self.builder.build_store(p, self.ctx.i8_type().const_int(ch as u64, false));
                }
                let out = self.gen_exec_piped(buf);
                self.set_str_ptr(slot, out);
            }
            "os::exec_stdin" => {
                // stdin 写入临时文件后走重定向（ANSI；对标解释器只返回 stdout）
                let e1 = self.gen_expr(&args[0])?;
                let cmd = self.load_p(e1);
                let e2 = self.gen_expr(&args[1])?;
                let inp = self.load_p(e2);
                let il = self.builder.build_call(self.strlen, &[inp.into()], "eil").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let tn = self.builder.build_global_string_ptr("xc_in.tmp", "eit").unwrap().as_pointer_value();
                let fopen = self.ext("fopen");
                let tf = self.builder.build_call(fopen, &[tn.into(), self.builder.build_global_string_ptr("wb", "eiw").unwrap().as_pointer_value().into()], "eif").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let _ = self.builder.build_call(self.ext("fwrite"), &[inp.into(), i64t.const_int(1, false).into(), il.into(), tf.into()], "eiw2").unwrap();
                let _ = self.builder.build_call(self.ext("fclose"), &[tf.into()], "eic").unwrap();
                let l = self.builder.build_call(self.strlen, &[cmd.into()], "exl2").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let buf = self.builder.build_call(self.malloc, &[self.builder.build_int_add(l, i64t.const_int(24, false), "exb3").unwrap().into()], "exb4").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let _ = self.builder.build_call(self.memcpy, &[buf.into(), cmd.into(), l.into()], "exm2");
                let suffix = " < xc_in.tmp 2>&1";
                for (k, ch) in suffix.bytes().chain(std::iter::once(0)).enumerate() {
                    let p = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[self.builder.build_int_add(l, i64t.const_int(k as u64, false), "exo2").unwrap()], "exp2").unwrap() };
                    let _ = self.builder.build_store(p, self.ctx.i8_type().const_int(ch as u64, false));
                }
                let out = self.gen_exec_piped(buf);
                let _ = self.builder.build_call(self.ext("remove"), &[tn.into()], "eirm").unwrap();
                self.set_str_ptr(slot, out);
            }
            "os::listdir" => {
                // FindFirstFileW 遍历 + qsort 排序（对标解释器排序后的文件名数组）
                let ev = self.gen_expr(&args[0])?;
                let (wp, wn) = self.utf8_to_wide_len(self.load_p(ev));
                let i8pt = self.ctx.i8_type().ptr_type(inkwell::AddressSpace::from(0));
                let wn64 = self.builder.build_int_z_extend(wn, i64t, "ldw").unwrap();
                // 模式串 path\*：拷贝 wp（含 NUL）后改写尾三个字符为 \ * 0
                let patn = self.builder.build_int_add(wn64, i64t.const_int(2, false), "ldn").unwrap();
                let pat = self.builder.build_call(self.malloc, &[self.builder.build_int_mul(patn, i64t.const_int(2, false), "ldb").unwrap().into()], "ldb2").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let pat16 = self.builder.build_pointer_cast(pat, self.ctx.i16_type().ptr_type(inkwell::AddressSpace::from(0)), "ldb3").unwrap();
                let copyn = self.builder.build_int_mul(self.builder.build_int_sub(wn64, i64t.const_int(1, false), "ldc").unwrap(), i64t.const_int(2, false), "ldc2").unwrap();
                let _ = self.builder.build_call(self.memcpy, &[pat.into(), wp.into(), copyn.into()], "ldm");
                let i16t = self.ctx.i16_type();
                let _ = self.builder.build_store(unsafe { self.builder.build_gep(i16t, pat16, &[self.builder.build_int_sub(wn64, i64t.const_int(1, false), "lds").unwrap()], "lds2") }.unwrap(), i16t.const_int(92, false));
                let _ = self.builder.build_store(unsafe { self.builder.build_gep(i16t, pat16, &[wn64], "lds3") }.unwrap(), i16t.const_int(42, false));
                let _ = self.builder.build_store(unsafe { self.builder.build_gep(i16t, pat16, &[self.builder.build_int_add(wn64, i64t.const_int(1, false), "lds4").unwrap()], "lds5") }.unwrap(), i16t.const_int(0, false));
                // WIN32_FIND_DATAW 596B；cFileName 在第 44 字节（wchar[22]）
                let fd = self.alloc(i32t.array_type(149), "wfd");
                let fd16 = self.builder.build_pointer_cast(fd, i16t.ptr_type(inkwell::AddressSpace::from(0)), "wfd2").unwrap();
                let cfn = unsafe { self.builder.build_gep(i16t, fd16, &[i16t.const_int(22, false)], "wfd3") }.unwrap();
                let h = self.builder.build_call(self.ext("FindFirstFileW"), &[pat16.into(), fd.into()], "ldf").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let hinv = self.builder.build_int_compare(IntPredicate::EQ, self.builder.build_ptr_to_int(h, i64t, "ldh").unwrap(), i64t.const_int((-1i64) as u64, false), "ldhi").unwrap();
                let emp = self.ctx.append_basic_block(f, "lde");
                let init = self.ctx.append_basic_block(f, "ldi");
                let body = self.ctx.append_basic_block(f, "ldb4");
                let skipb = self.ctx.append_basic_block(f, "ldsk");
                let colb = self.ctx.append_basic_block(f, "ldcl");
                let grb = self.ctx.append_basic_block(f, "ldgr");
                let stb = self.ctx.append_basic_block(f, "ldst");
                let nextb = self.ctx.append_basic_block(f, "ldn");
                let exitb = self.ctx.append_basic_block(f, "ldx");
                let jinit = self.ctx.append_basic_block(f, "ldji");
                let jhead = self.ctx.append_basic_block(f, "ldjh");
                let jbd = self.ctx.append_basic_block(f, "ldjb");
                let jmg = self.ctx.append_basic_block(f, "ldjm");
                let ldend = self.ctx.append_basic_block(f, "ldend");
                let _ = self.builder.build_conditional_branch(hinv, emp, init);
                // 空目录：空数组直通结尾
                self.builder.position_at_end(emp);
                self.set_array(slot, self.null_ptr(), i64t.const_int(0, false));
                let _ = self.builder.build_unconditional_branch(ldend);
                self.builder.position_at_end(init);
                let cur0 = self.builder.build_call(self.malloc, &[i64t.const_int(128, false).into()], "ldi2").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let _ = self.builder.build_unconditional_branch(body);
                self.builder.position_at_end(body);
                let cur = self.builder.build_phi(i8pt, "ldcur").unwrap();
                let cap = self.builder.build_phi(i64t, "ldcap").unwrap();
                let cnt = self.builder.build_phi(i64t, "ldcnt").unwrap();
                cur.add_incoming(&[(&cur0, init)]);
                cap.add_incoming(&[(&i64t.const_int(16, false), init)]);
                cnt.add_incoming(&[(&i64t.const_int(0, false), init)]);
                let c0 = self.builder.build_load(i16t, cfn, "ldc0").unwrap().into_int_value();
                let isdot = self.builder.build_int_compare(IntPredicate::EQ, c0, i16t.const_int(46, false), "ldd").unwrap();
                let _ = self.builder.build_conditional_branch(isdot, skipb, colb);
                // "." ".." 直接跳过
                self.builder.position_at_end(skipb);
                let c1 = self.builder.build_load(i16t, unsafe { self.builder.build_gep(i16t, cfn, &[i16t.const_int(1, false)], "ldd2") }.unwrap(), "ldd3").unwrap().into_int_value();
                let isdot2 = self.builder.build_int_compare(IntPredicate::EQ, c1, i16t.const_int(0, false), "ldd4").unwrap();
                let c1b = self.builder.build_int_compare(IntPredicate::EQ, c1, i16t.const_int(46, false), "ldd5").unwrap();
                let c2 = self.builder.build_load(i16t, unsafe { self.builder.build_gep(i16t, cfn, &[i16t.const_int(2, false)], "ldd6") }.unwrap(), "ldd7").unwrap().into_int_value();
                let isdot3 = self.builder.build_and(c1b, self.builder.build_int_compare(IntPredicate::EQ, c2, i16t.const_int(0, false), "ldd8").unwrap(), "ldd9").unwrap();
                let _skip2 = self.builder.build_or(isdot2, isdot3, "or_os").unwrap();
                let _ = self.builder.build_unconditional_branch(nextb);
                // 收集：宽文件名转 UTF-8，满则扩容
                self.builder.position_at_end(colb);
                let u8 = self.wide_to_utf8(cfn);
                let full = self.builder.build_int_compare(IntPredicate::EQ, cnt.as_basic_value().into_int_value(), cap.as_basic_value().into_int_value(), "ldf2").unwrap();
                let _ = self.builder.build_conditional_branch(full, grb, stb);
                self.builder.position_at_end(grb);
                let cap2 = self.builder.build_int_mul(cap.as_basic_value().into_int_value(), i64t.const_int(2, false), "ldg2").unwrap();
                let nb2 = self.builder.build_call(self.malloc, &[self.builder.build_int_mul(cap2, i64t.const_int(8, false), "ldg3").unwrap().into()], "ldg4").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let _ = self.builder.build_call(self.memcpy, &[nb2.into(), cur.as_basic_value().into_pointer_value().into(), self.builder.build_int_mul(cap.as_basic_value().into_int_value(), i64t.const_int(8, false), "ldg5").unwrap().into()], "ldg6");
                let _ = self.builder.build_call(self.ext("free"), &[cur.as_basic_value().into_pointer_value().into()], "ldg7").unwrap();
                let _ = self.builder.build_unconditional_branch(stb);
                self.builder.position_at_end(stb);
                let cur2 = self.builder.build_phi(i8pt, "ldcur2").unwrap();
                let cap2v = self.builder.build_phi(i64t, "ldcap2").unwrap();
                cur2.add_incoming(&[(&cur.as_basic_value().into_pointer_value(), colb), (&nb2, grb)]);
                cap2v.add_incoming(&[(&cap.as_basic_value().into_int_value(), colb), (&cap2, grb)]);
                let cur2v = cur2.as_basic_value().into_pointer_value();
                let arrp = self.builder.build_pointer_cast(cur2v, i8pt.ptr_type(inkwell::AddressSpace::from(0)), "ldsa").unwrap();
                let slotp = unsafe { self.builder.build_gep(i8pt, arrp, &[cnt.as_basic_value().into_int_value()], "ldsl") }.unwrap();
                let _ = self.builder.build_store(slotp, u8);
                let cnt2 = self.builder.build_int_add(cnt.as_basic_value().into_int_value(), i64t.const_int(1, false), "ldk2").unwrap();
                let _ = self.builder.build_unconditional_branch(nextb);
                self.builder.position_at_end(nextb);
                let ncur = self.builder.build_phi(i8pt, "ldnc").unwrap();
                let ncap = self.builder.build_phi(i64t, "ldncp").unwrap();
                let ncnt = self.builder.build_phi(i64t, "ldnk").unwrap();
                ncur.add_incoming(&[(&cur.as_basic_value().into_pointer_value(), skipb), (&cur2.as_basic_value().into_pointer_value(), stb)]);
                ncap.add_incoming(&[(&cap.as_basic_value().into_int_value(), skipb), (&cap2v.as_basic_value().into_int_value(), stb)]);
                ncnt.add_incoming(&[(&cnt.as_basic_value().into_int_value(), skipb), (&cnt2, stb)]);
                // 回边：body 的 phi 追加来自 nextb 的值
                cur.add_incoming(&[(&ncur.as_basic_value().into_pointer_value(), nextb)]);
                cap.add_incoming(&[(&ncap.as_basic_value().into_int_value(), nextb)]);
                cnt.add_incoming(&[(&ncnt.as_basic_value().into_int_value(), nextb)]);
                let more = self.builder.build_call(self.ext("FindNextFileW"), &[h.into(), fd.into()], "ldn2").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let again = self.builder.build_int_compare(IntPredicate::NE, more, i32t.const_int(0, false), "ldn3").unwrap();
                let _ = self.builder.build_conditional_branch(again, body, exitb);
                // 退出：关闭句柄，qsort 排序，构造结果数组
                self.builder.position_at_end(exitb);
                let _ = self.builder.build_call(self.ext("FindClose"), &[h.into()], "ldx2").unwrap();
                let qs = self.ensure_qstrcmp();
                let qsp = qs.as_global_value().as_pointer_value();
                let _ = self.builder.build_call(self.ext("qsort"), &[ncur.as_basic_value().into_pointer_value().into(), ncnt.as_basic_value().into_int_value().into(), i64t.const_int(8, false).into(), qsp.into()], "ldq").unwrap();
                let n64 = ncnt.as_basic_value().into_int_value();
                let arrb = self.builder.build_int_mul(n64, i64t.const_int(32, false), "lda2").unwrap();
                let arr = self.builder.build_call(self.malloc, &[arrb.into()], "lda3").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let arrx = self.builder.build_pointer_cast(arr, self.xval_ptr(), "lda4").unwrap();
                let _ = self.builder.build_unconditional_branch(jinit);
                self.builder.position_at_end(jinit);
                let _ = self.builder.build_unconditional_branch(jhead);
                self.builder.position_at_end(jhead);
                let j = self.builder.build_phi(i64t, "ldaj").unwrap();
                j.add_incoming(&[(&i64t.const_int(0, false), jinit)]);
                let cond = self.builder.build_int_compare(IntPredicate::ULT, j.as_basic_value().into_int_value(), n64, "ldac").unwrap();
                let _ = self.builder.build_conditional_branch(cond, jbd, jmg);
                self.builder.position_at_end(jbd);
                let el = unsafe { self.builder.build_gep(self.xval_ty, arrx, &[j.as_basic_value().into_int_value()], "ldae") }.unwrap();
                let sp = self.builder.build_load(i8pt, unsafe { self.builder.build_gep(i8pt, arrp, &[j.as_basic_value().into_int_value()], "ldas") }.unwrap(), "ldas2").unwrap().into_pointer_value();
                self.set_str_ptr(el, sp);
                let j2 = self.builder.build_int_add(j.as_basic_value().into_int_value(), i64t.const_int(1, false), "ldaj2").unwrap();
                j.add_incoming(&[(&j2, jbd)]);
                let _ = self.builder.build_unconditional_branch(jhead);
                self.builder.position_at_end(jmg);
                self.set_array(slot, arr, n64);
                let _ = self.builder.build_unconditional_branch(ldend);
                self.builder.position_at_end(ldend);
            }
            "os::basename" | "os::dirname" | "os::split" | "os::splitext" => {
                // 共用：定位最后一个路径分隔符，按需切出文件名/目录/扩展名
                let ev = self.gen_expr(&args[0])?;
                let s = self.load_p(ev);
                let l = self.builder.build_call(self.strlen, &[s.into()], "ptl").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                // 正向扫描最后一个 '/' 或 '\\' 的下标（无则 -1）
                let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let head = self.ctx.append_basic_block(f, "pth");
                let body = self.ctx.append_basic_block(f, "ptb");
                let done = self.ctx.append_basic_block(f, "ptd");
                let i8t = self.ctx.i8_type();
                // 当前块可能已有指令：先切入口块 ptq，phi 建在循环头 pth 顶（前驱：原当前块 / ptb）
                let cur0 = self.builder.get_insert_block().unwrap();
                let preq = self.ctx.append_basic_block(f, "ptq");
                let _ = self.builder.build_unconditional_branch(preq);
                self.builder.position_at_end(preq);
                let _ = self.builder.build_unconditional_branch(head);
                self.builder.position_at_end(head);
                let idx = self.builder.build_phi(i64t, "pti").unwrap();
                idx.add_incoming(&[(&i64t.const_int((-1i64) as u64, false), preq)]);
                let j = self.builder.build_phi(i64t, "ptj").unwrap();
                j.add_incoming(&[(&i64t.const_int(0, false), preq)]);
                let inrange = self.builder.build_int_compare(IntPredicate::ULT, j.as_basic_value().into_int_value(), l, "ptc").unwrap();
                let _ = self.builder.build_conditional_branch(inrange, body, done);
                self.builder.position_at_end(body);
                let ch = self.builder.build_load(i8t, unsafe { self.builder.build_gep(i8t, s, &[j.as_basic_value().into_int_value()], "ptg") }.unwrap(), "ptch").unwrap().into_int_value();
                let s1 = self.builder.build_int_compare(IntPredicate::EQ, ch, i8t.const_int(92, false), "pts1").unwrap();
                let s2 = self.builder.build_int_compare(IntPredicate::EQ, ch, i8t.const_int(47, false), "pts2").unwrap();
                let issep = self.builder.build_or(s1, s2, "or_os").unwrap();
                let ni = self.builder.build_select(issep, j.as_basic_value().into_int_value(), idx.as_basic_value().into_int_value(), "ptn").unwrap().into_int_value();
                let nj = self.builder.build_int_add(j.as_basic_value().into_int_value(), i64t.const_int(1, false), "ptj2").unwrap();
                idx.add_incoming(&[(&ni, body)]);
                j.add_incoming(&[(&nj, body)]);
                let _ = self.builder.build_unconditional_branch(head);
                self.builder.position_at_end(done);
                let sepidx = idx.as_basic_value().into_int_value();
                match name {
                    "os::basename" => {
                        self.emit_basename(slot, s, l, sepidx);
                    }
                    "os::dirname" => {
                        self.emit_dirname(slot, s, sepidx);
                    }
                    "os::split" => {
                        // [目录, 文件名] 数组
                        let arr = self.builder.build_call(self.malloc, &[i64t.const_int(64, false).into()], "sparr").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                        let arrx = self.builder.build_pointer_cast(arr, self.xval_ptr(), "spax").unwrap();
                        let el0 = unsafe { self.builder.build_gep(self.xval_ty, arrx, &[i64t.const_int(0, false)], "spe0") }.unwrap();
                        let el1 = unsafe { self.builder.build_gep(self.xval_ty, arrx, &[i64t.const_int(1, false)], "spe1") }.unwrap();
                        self.emit_dirname(el0, s, sepidx);
                        self.emit_basename(el1, s, l, sepidx);
                        self.set_array(slot, arr, i64t.const_int(2, false));
                    }
                    "os::splitext" => {
                        // 从尾向首扫 '.'（不含文件名首字符，对标 Python splitext）
                        // done 块此时已有终结指令（外层循环的条件分支），PHI 必须建在新入口块顶
                        let pre = self.ctx.append_basic_block(f, "sxp");
                        let _ = self.builder.build_unconditional_branch(pre);
                        self.builder.position_at_end(pre);
                        let shead = self.ctx.append_basic_block(f, "sxh");
                        let sbody = self.ctx.append_basic_block(f, "sxb");
                        let scont = self.ctx.append_basic_block(f, "sxc");
                        let sdone = self.ctx.append_basic_block(f, "sxd");
                        let fb = self.ctx.append_basic_block(f, "sxf");
                        let nb2 = self.ctx.append_basic_block(f, "sxn");
                        let mg = self.ctx.append_basic_block(f, "sxm");
                        let m1 = i64t.const_int((-1i64) as u64, false);
                        let l1 = self.builder.build_int_sub(l, i64t.const_int(1, false), "sxl1").unwrap();
                        let _ = self.builder.build_unconditional_branch(shead);
                        // 循环变量 phi 建在 shead 顶（前驱：sxp / sxc）
                        self.builder.position_at_end(shead);
                        let j = self.builder.build_phi(i64t, "sxj").unwrap();
                        j.add_incoming(&[(&l1, pre)]);
                        let limit = self.builder.build_int_add(sepidx, i64t.const_int(2, false), "sxlim").unwrap();
                        let goon = self.builder.build_int_compare(IntPredicate::SGE, j.as_basic_value().into_int_value(), limit, "sxg").unwrap();
                        let _ = self.builder.build_conditional_branch(goon, sbody, sdone);
                        self.builder.position_at_end(sbody);
                        let ch = self.builder.build_load(i8t, unsafe { self.builder.build_gep(i8t, s, &[j.as_basic_value().into_int_value()], "sxg") }.unwrap(), "sxch").unwrap().into_int_value();
                        let isdot = self.builder.build_int_compare(IntPredicate::EQ, ch, i8t.const_int(46, false), "sxd").unwrap();
                        let _ = self.builder.build_conditional_branch(isdot, sdone, scont);
                        self.builder.position_at_end(scont);
                        let j2 = self.builder.build_int_sub(j.as_basic_value().into_int_value(), i64t.const_int(1, false), "sxj2").unwrap();
                        j.add_incoming(&[(&j2, scont)]);
                        let _ = self.builder.build_unconditional_branch(shead);
                        // dot 位置 phi 建在 sdone 顶（前驱：shead 未找到 / sbody 找到）
                        self.builder.position_at_end(sdone);
                        let jdot = self.builder.build_phi(i64t, "sxdot").unwrap();
                        jdot.add_incoming(&[(&m1, shead), (&j.as_basic_value().into_int_value(), sbody)]);
                        let found = self.builder.build_int_compare(IntPredicate::NE, jdot.as_basic_value().into_int_value(), m1, "sxf2").unwrap();
                        // 结果数组两槽先分配（须在 sdone 终结指令之前），两个分支分别填写
                        let arr = self.builder.build_call(self.malloc, &[i64t.const_int(64, false).into()], "sxarr").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                        let arrx = self.builder.build_pointer_cast(arr, self.xval_ptr(), "sxax").unwrap();
                        let el0 = unsafe { self.builder.build_gep(self.xval_ty, arrx, &[i64t.const_int(0, false)], "sxe0") }.unwrap();
                        let el1 = unsafe { self.builder.build_gep(self.xval_ty, arrx, &[i64t.const_int(1, false)], "sxe1") }.unwrap();
                        let _ = self.builder.build_conditional_branch(found, fb, nb2);
                        self.builder.position_at_end(fb);
                        self.emit_sub(el0, s, i64t.const_int(0, false), jdot.as_basic_value().into_int_value());
                        let elen = self.builder.build_int_sub(l, jdot.as_basic_value().into_int_value(), "sxel").unwrap();
                        self.emit_sub(el1, s, jdot.as_basic_value().into_int_value(), elen);
                        let _ = self.builder.build_unconditional_branch(mg);
                        self.builder.position_at_end(nb2);
                        self.emit_sub(el0, s, i64t.const_int(0, false), l);
                        self.set_str(el1, "");
                        let _ = self.builder.build_unconditional_branch(mg);
                        self.builder.position_at_end(mg);
                        self.set_array(slot, arr, i64t.const_int(2, false));
                    }
                    _ => {}
                }
            }
            // ===== net_*：TCP 网络内建（对标 lib.rs net_*；句柄统一用 SOCKET 整数表示）=====
            "net_connect" => {
                let wsaf = self.ensure_wsa();
                let _ = self.builder.build_call(wsaf, &[], "ncw");
                let e1 = self.gen_expr(&args[0])?;
                let host = self.load_p(e1);
                let e2 = self.gen_expr(&args[1])?;
                let port = self.load_i(e2);
                let fmtd = self.builder.build_global_string_ptr("%d", "ncpf").unwrap();
                let pbuf = self.alloc(self.ctx.i8_type().array_type(16), "ncp");
                let _ = self.builder.build_call(self.ext("snprintf"), &[pbuf.into(), i64t.const_int(16, false).into(), fmtd.as_pointer_value().into(), port.into()], "ncp2");
                // addrinfo x64：flags@0 family@4 socktype@8 protocol@12 addrlen@16 canonname@24 addr@32 next@40
                let hints = self.builder.build_call(self.ext("calloc"), &[i64t.const_int(48, false).into(), i64t.const_int(1, false).into()], "nch").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let h32 = self.builder.build_pointer_cast(hints, i32t.ptr_type(inkwell::AddressSpace::from(0)), "nch2").unwrap();
                let _ = self.builder.build_store(h32, i32t.const_int(2, false)); // ai_family=AF_INET
                let _ = self.builder.build_store(unsafe { self.builder.build_gep(i32t, h32, &[i64t.const_int(2, false)], "nch4") }.unwrap(), i32t.const_int(1, false)); // ai_socktype=SOCK_STREAM
                let resp = self.alloc(i8pt, "ncr");
                let _ = self.builder.build_store(resp, i8pt.const_null());
                let rc = self.builder.build_call(self.ext("getaddrinfo"), &[host.into(), pbuf.into(), hints.into(), resp.into()], "ncg").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let gf = self.ctx.append_basic_block(f, "ncgf");
                let ok = self.ctx.append_basic_block(f, "ncok");
                let mg = self.ctx.append_basic_block(f, "ncmg");
                let rok = self.builder.build_int_compare(inkwell::IntPredicate::EQ, rc, c0, "ncgr").unwrap();
                let _ = self.builder.build_conditional_branch(rok, ok, gf);
                self.builder.position_at_end(gf);
                self.set_i64_rt(slot, cm1);
                let _ = self.builder.build_unconditional_branch(mg);
                self.builder.position_at_end(ok);
                let res = self.builder.build_load(i8pt, resp, "ncr2").unwrap().into_pointer_value();
                let fam = self.builder.build_load(i32t, unsafe { self.builder.build_gep(i32t, self.builder.build_pointer_cast(res, i32t.ptr_type(inkwell::AddressSpace::from(0)), "ncf1").unwrap(), &[i64t.const_int(1, false)], "ncf") }.unwrap(), "ncf2").unwrap().into_int_value();
                let st = self.builder.build_load(i32t, unsafe { self.builder.build_gep(i32t, self.builder.build_pointer_cast(res, i32t.ptr_type(inkwell::AddressSpace::from(0)), "ncs1").unwrap(), &[i64t.const_int(2, false)], "ncs") }.unwrap(), "ncs2").unwrap().into_int_value();
                let pr = self.builder.build_load(i32t, unsafe { self.builder.build_gep(i32t, self.builder.build_pointer_cast(res, i32t.ptr_type(inkwell::AddressSpace::from(0)), "ncp3").unwrap(), &[i64t.const_int(3, false)], "ncp4") }.unwrap(), "ncp5").unwrap().into_int_value();
                let sock = self.builder.build_call(self.ext("socket"), &[fam.into(), st.into(), pr.into()], "ncsk").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let addrp = self.builder.build_load(i8pt, unsafe { self.builder.build_gep(self.ctx.i8_type(), res, &[i64t.const_int(32, false)], "ncad") }.unwrap(), "ncad2").unwrap().into_pointer_value();
                let alen = self.builder.build_load(i64t, unsafe { self.builder.build_gep(i64t, self.builder.build_pointer_cast(res, i64t.ptr_type(inkwell::AddressSpace::from(0)), "ncal").unwrap(), &[i64t.const_int(2, false)], "ncal2") }.unwrap(), "ncal3").unwrap().into_int_value();
                let crc = self.builder.build_call(self.ext("connect"), &[sock.into(), addrp.into(), self.builder.build_int_truncate(alen, i32t, "ncal4").unwrap().into()], "ncc").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let _ = self.builder.build_call(self.ext("freeaddrinfo"), &[res.into()], "ncfa");
                // SO_RCVTIMEO = 5000ms（对标解释器 set_read_timeout(5s)）
                let tv = self.alloc(i32t, "nctv");
                let _ = self.builder.build_store(tv, i32t.const_int(5000, false));
                let _ = self.builder.build_call(self.ext("setsockopt"), &[sock.into(), i32t.const_int(0xFFFF, false).into(), i32t.const_int(0x1006, false).into(), self.builder.build_pointer_cast(tv, i8pt, "nctv2").unwrap().into(), i32t.const_int(4, false).into()], "ncss");
                let bad = self.builder.build_int_compare(inkwell::IntPredicate::NE, crc, c0, "ncb").unwrap();
                let v = self.builder.build_select(bad, i64t.const_int((-1i64) as u64, false), sock, "ncv").unwrap().into_int_value();
                self.set_i64_rt(slot, v);
                let _ = self.builder.build_unconditional_branch(mg);
                self.builder.position_at_end(mg);
            }
            "net_send" => {
                let e1 = self.gen_expr(&args[0])?;
                let sock = self.load_i(e1);
                let e2 = self.gen_expr(&args[1])?;
                let data = self.load_p(e2);
                let l = self.builder.build_call(self.strlen, &[data.into()], "nsl").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let n = self.builder.build_call(self.ext("send"), &[sock.into(), data.into(), self.builder.build_int_truncate(l, i32t, "nst").unwrap().into(), i32t.const_int(0, false).into()], "nsn").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                self.set_i64_rt(slot, self.builder.build_int_s_extend(n, i64t, "nsx").unwrap());
            }
            "net_recv" => {
                let e1 = self.gen_expr(&args[0])?;
                let sock = self.load_i(e1);
                let e2 = self.gen_expr(&args[1])?;
                let max = self.load_i(e2);
                let buf = self.builder.build_call(self.malloc, &[max.into()], "nrb").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let n = self.builder.build_call(self.ext("recv"), &[sock.into(), buf.into(), self.builder.build_int_truncate(max, i32t, "nrt").unwrap().into(), i32t.const_int(0, false).into()], "nrn").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let pos = self.builder.build_int_compare(inkwell::IntPredicate::SGT, n, c0, "nrp").unwrap();
                let nz = self.builder.build_select(pos, n, c0, "nrz").unwrap().into_int_value();
                let nz64 = self.builder.build_int_z_extend(nz, i64t, "nrz2").unwrap();
                let endp = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[nz64], "nre") }.unwrap();
                let _ = self.builder.build_store(endp, self.ctx.i8_type().const_int(0, false));
                self.set_str_ptr(slot, buf);
            }
            "net_recv_all" => {
                let e1 = self.gen_expr(&args[0])?;
                let sock = self.load_i(e1);
                let cap = i64t.const_int(1 << 20, false);
                let buf = self.builder.build_call(self.malloc, &[cap.into()], "nab").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let init = self.ctx.append_basic_block(f, "nai");
                let head = self.ctx.append_basic_block(f, "nah");
                let body = self.ctx.append_basic_block(f, "nab2");
                let done = self.ctx.append_basic_block(f, "nad");
                let _ = self.builder.build_unconditional_branch(init);
                self.builder.position_at_end(init);
                let _ = self.builder.build_unconditional_branch(head);
                self.builder.position_at_end(head);
                let total = self.builder.build_phi(i64t, "nat").unwrap();
                total.add_incoming(&[(&i64t.const_int(0, false), init)]);
                let room = self.builder.build_int_sub(cap, total.as_basic_value().into_int_value(), "nar").unwrap();
                let p = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[total.as_basic_value().into_int_value()], "nap") }.unwrap();
                let n = self.builder.build_call(self.ext("recv"), &[sock.into(), p.into(), self.builder.build_int_truncate(room, i32t, "nat2").unwrap().into(), i32t.const_int(0, false).into()], "nan").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let pos = self.builder.build_int_compare(inkwell::IntPredicate::SGT, n, c0, "naq").unwrap();
                let _ = self.builder.build_conditional_branch(pos, body, done);
                self.builder.position_at_end(body);
                let t2 = self.builder.build_int_add(total.as_basic_value().into_int_value(), self.builder.build_int_s_extend(n, i64t, "nax").unwrap(), "nat3").unwrap();
                total.add_incoming(&[(&t2, body)]);
                let _ = self.builder.build_unconditional_branch(head);
                self.builder.position_at_end(done);
                let endp = unsafe { self.builder.build_gep(self.ctx.i8_type(), buf, &[total.as_basic_value().into_int_value()], "nae") }.unwrap();
                let _ = self.builder.build_store(endp, self.ctx.i8_type().const_int(0, false));
                self.set_str_ptr(slot, buf);
            }
            "net_close" => {
                let e1 = self.gen_expr(&args[0])?;
                let sock = self.load_i(e1);
                let _ = self.builder.build_call(self.ext("closesocket"), &[sock.into()], "ncl");
                self.set_i64_rt(slot, i64t.const_int(0, false));
            }
            "net_listen" => {
                let wsaf = self.ensure_wsa();
                let _ = self.builder.build_call(wsaf, &[], "nlw");
                let e1 = self.gen_expr(&args[0])?;
                let port = self.load_i(e1);
                let fmtd = self.builder.build_global_string_ptr("%d", "nlpf").unwrap();
                let pbuf = self.alloc(self.ctx.i8_type().array_type(16), "nlp");
                let _ = self.builder.build_call(self.ext("snprintf"), &[pbuf.into(), i64t.const_int(16, false).into(), fmtd.as_pointer_value().into(), port.into()], "nlp2");
                let hints = self.builder.build_call(self.ext("calloc"), &[i64t.const_int(48, false).into(), i64t.const_int(1, false).into()], "nlh").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let h32 = self.builder.build_pointer_cast(hints, i32t.ptr_type(inkwell::AddressSpace::from(0)), "nlh2").unwrap();
                let _ = self.builder.build_store(h32, i32t.const_int(1, false)); // ai_flags=AI_PASSIVE
                let _ = self.builder.build_store(unsafe { self.builder.build_gep(i32t, h32, &[i64t.const_int(1, false)], "nlh3") }.unwrap(), i32t.const_int(2, false)); // AF_INET
                let _ = self.builder.build_store(unsafe { self.builder.build_gep(i32t, h32, &[i64t.const_int(2, false)], "nlh4") }.unwrap(), i32t.const_int(1, false)); // SOCK_STREAM
                let resp = self.alloc(i8pt, "nlr");
                let _ = self.builder.build_store(resp, i8pt.const_null());
                let rc = self.builder.build_call(self.ext("getaddrinfo"), &[i8pt.const_null().into(), pbuf.into(), hints.into(), resp.into()], "nlg").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let gf = self.ctx.append_basic_block(f, "nlgf");
                let ok = self.ctx.append_basic_block(f, "nlok");
                let mg = self.ctx.append_basic_block(f, "nlmg");
                let rok = self.builder.build_int_compare(inkwell::IntPredicate::EQ, rc, c0, "nlgr").unwrap();
                let _ = self.builder.build_conditional_branch(rok, ok, gf);
                self.builder.position_at_end(gf);
                self.set_i64_rt(slot, cm1);
                let _ = self.builder.build_unconditional_branch(mg);
                self.builder.position_at_end(ok);
                let res = self.builder.build_load(i8pt, resp, "nlr2").unwrap().into_pointer_value();
                let r32 = self.builder.build_pointer_cast(res, i32t.ptr_type(inkwell::AddressSpace::from(0)), "nlr3").unwrap();
                let fam = self.builder.build_load(i32t, unsafe { self.builder.build_gep(i32t, r32, &[i64t.const_int(1, false)], "nlf") }.unwrap(), "nlf2").unwrap().into_int_value();
                let st = self.builder.build_load(i32t, unsafe { self.builder.build_gep(i32t, r32, &[i64t.const_int(2, false)], "nls") }.unwrap(), "nls2").unwrap().into_int_value();
                let pr = self.builder.build_load(i32t, unsafe { self.builder.build_gep(i32t, r32, &[i64t.const_int(3, false)], "nlp3") }.unwrap(), "nlp4").unwrap().into_int_value();
                let sock = self.builder.build_call(self.ext("socket"), &[fam.into(), st.into(), pr.into()], "nlsk").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let addrp = self.builder.build_load(i8pt, unsafe { self.builder.build_gep(self.ctx.i8_type(), res, &[i64t.const_int(32, false)], "nlad") }.unwrap(), "nlad2").unwrap().into_pointer_value();
                let alen = self.builder.build_load(i64t, unsafe { self.builder.build_gep(i64t, self.builder.build_pointer_cast(res, i64t.ptr_type(inkwell::AddressSpace::from(0)), "nlal").unwrap(), &[i64t.const_int(2, false)], "nlal2") }.unwrap(), "nlal3").unwrap().into_int_value();
                let brc = self.builder.build_call(self.ext("bind"), &[sock.into(), addrp.into(), self.builder.build_int_truncate(alen, i32t, "nlal4").unwrap().into()], "nlbd").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let _ = self.builder.build_call(self.ext("listen"), &[sock.into(), i32t.const_int(16, false).into()], "nll");
                let _ = self.builder.build_call(self.ext("freeaddrinfo"), &[res.into()], "nlfa");
                let bad = self.builder.build_int_compare(inkwell::IntPredicate::NE, brc, c0, "nlb2").unwrap();
                let v = self.builder.build_select(bad, i64t.const_int((-1i64) as u64, false), sock, "nlv").unwrap().into_int_value();
                self.set_i64_rt(slot, v);
                let _ = self.builder.build_unconditional_branch(mg);
                self.builder.position_at_end(mg);
            }
            "net_accept" => {
                let e1 = self.gen_expr(&args[0])?;
                let sock = self.load_i(e1);
                let abuf = self.alloc(self.ctx.i8_type().array_type(16), "naa");
                let lenp = self.alloc(i32t, "nal");
                let _ = self.builder.build_store(lenp, i32t.const_int(16, false));
                let s2 = self.builder.build_call(self.ext("accept"), &[sock.into(), self.builder.build_pointer_cast(abuf, i8pt, "naa2").unwrap().into(), self.builder.build_pointer_cast(lenp, i8pt, "nal2").unwrap().into()], "nac").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                // 读超时 120s（对标解释器 net_accept）
                let tv = self.alloc(i32t, "natv");
                let _ = self.builder.build_store(tv, i32t.const_int(120000, false));
                let _ = self.builder.build_call(self.ext("setsockopt"), &[s2.into(), i32t.const_int(0xFFFF, false).into(), i32t.const_int(0x1006, false).into(), self.builder.build_pointer_cast(tv, i8pt, "natv2").unwrap().into(), i32t.const_int(4, false).into()], "nass");
                self.set_i64_rt(slot, s2);
            }
            "net_resolve" => {
                let wsaf = self.ensure_wsa();
                let _ = self.builder.build_call(wsaf, &[], "nrw");
                let e1 = self.gen_expr(&args[0])?;
                let host = self.load_p(e1);
                let hints = self.builder.build_call(self.ext("calloc"), &[i64t.const_int(48, false).into(), i64t.const_int(1, false).into()], "nrh").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let h32 = self.builder.build_pointer_cast(hints, i32t.ptr_type(inkwell::AddressSpace::from(0)), "nrh2").unwrap();
                let _ = self.builder.build_store(unsafe { self.builder.build_gep(i32t, h32, &[i64t.const_int(1, false)], "nrh3") }.unwrap(), i32t.const_int(2, false)); // AF_INET（inet_ntoa 只支持 IPv4，避免 AF_UNSPEC 首结果为 v6）
                let _ = self.builder.build_store(unsafe { self.builder.build_gep(i32t, h32, &[i64t.const_int(2, false)], "nrh4") }.unwrap(), i32t.const_int(1, false)); // SOCK_STREAM
                let resp = self.alloc(i8pt, "nrr");
                let _ = self.builder.build_store(resp, i8pt.const_null());
                let rc = self.builder.build_call(self.ext("getaddrinfo"), &[host.into(), i8pt.const_null().into(), hints.into(), resp.into()], "nrg").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let gf = self.ctx.append_basic_block(f, "nrgf");
                let ok = self.ctx.append_basic_block(f, "nrok");
                let mg = self.ctx.append_basic_block(f, "nrmg");
                let rok = self.builder.build_int_compare(inkwell::IntPredicate::EQ, rc, c0, "nrgr").unwrap();
                let _ = self.builder.build_conditional_branch(rok, ok, gf);
                self.builder.position_at_end(gf);
                self.set_str_ptr(slot, i8pt.const_null());
                let _ = self.builder.build_unconditional_branch(mg);
                self.builder.position_at_end(ok);
                let res = self.builder.build_load(i8pt, resp, "nrr2").unwrap().into_pointer_value();
                let addrp = self.builder.build_load(i8pt, unsafe { self.builder.build_gep(self.ctx.i8_type(), res, &[i64t.const_int(32, false)], "nrad") }.unwrap(), "nrad2").unwrap().into_pointer_value();
                // sockaddr_in：family u16@0 port u16@2 sin_addr u32@4 → i32 下标 1
                let sin = self.builder.build_load(i32t, unsafe { self.builder.build_gep(i32t, self.builder.build_pointer_cast(addrp, i32t.ptr_type(inkwell::AddressSpace::from(0)), "nrsi").unwrap(), &[i64t.const_int(1, false)], "nrsi2") }.unwrap(), "nrsi3").unwrap().into_int_value();
                let ip = self.builder.build_call(self.ext("inet_ntoa"), &[sin.into()], "nrip").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                self.set_str_ptr(slot, ip);
                let _ = self.builder.build_call(self.ext("freeaddrinfo"), &[res.into()], "nrfa");
                let _ = self.builder.build_unconditional_branch(mg);
                self.builder.position_at_end(mg);
            }
            "net_curl" => {
                // curl 子进程，-w 附加 "\n===XL=<code>===" 尾标记，截出 {status, body}（对标解释器 net_curl）
                let e1 = self.gen_expr(&args[0])?;
                let method = self.load_p(e1);
                let e2 = self.gen_expr(&args[1])?;
                let url = self.load_p(e2);
                let bodyp = if args.len() > 2 {
                    let e3 = self.gen_expr(&args[2])?;
                    self.load_p(e3)
                } else {
                    self.builder.build_global_string_ptr("", "ncbe").unwrap().as_pointer_value()
                };
                let cmd = self.builder.build_call(self.malloc, &[i64t.const_int(1 << 20, false).into()], "ncc").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let fmt1 = self.builder.build_global_string_ptr("curl -s -S -L --noproxy * -A xlang/0.4 -w \"\\n===XL=%{http_code}===\" -X %s", "ncf1").unwrap();
                let o1 = self.builder.build_call(self.ext("snprintf"), &[cmd.into(), i64t.const_int(1 << 20, false).into(), fmt1.as_pointer_value().into(), method.into()], "nco1").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let o1x = self.builder.build_int_s_extend(o1, i64t, "nco1x").unwrap();
                // body 非空才追加 --data-binary
                let bl = self.builder.build_call(self.strlen, &[bodyp.into()], "ncbl").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let f = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let hb = self.ctx.append_basic_block(f, "nchb");
                let nb = self.ctx.append_basic_block(f, "ncnb");
                let m1 = self.ctx.append_basic_block(f, "ncm1");
                let hasb = self.builder.build_int_compare(inkwell::IntPredicate::NE, bl, i64t.const_int(0, false), "nchs").unwrap();
                let _ = self.builder.build_conditional_branch(hasb, hb, nb);
                self.builder.position_at_end(hb);
                let fmt2 = self.builder.build_global_string_ptr(" --data-binary %s", "ncf2").unwrap();
                let rest1 = self.builder.build_int_sub(i64t.const_int(1 << 20, false), o1x, "ncr1").unwrap();
                let o2 = self.builder.build_call(self.ext("snprintf"), &[unsafe { self.builder.build_gep(self.ctx.i8_type(), cmd, &[o1x], "ncp1") }.unwrap().into(), rest1.into(), fmt2.as_pointer_value().into(), bodyp.into()], "nco2").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                let o2x = self.builder.build_int_add(o1x, self.builder.build_int_s_extend(o2, i64t, "nco2x").unwrap(), "ncp2").unwrap();
                let _ = self.builder.build_unconditional_branch(m1);
                self.builder.position_at_end(nb);
                let _ = self.builder.build_unconditional_branch(m1);
                self.builder.position_at_end(m1);
                let off = self.builder.build_phi(i64t, "ncof").unwrap();
                off.add_incoming(&[(&o2x, hb), (&o1x, nb)]);
                let fmt3 = self.builder.build_global_string_ptr(" %s", "ncf3").unwrap();
                let rest2 = self.builder.build_int_sub(i64t.const_int(1 << 20, false), off.as_basic_value().into_int_value(), "ncr2").unwrap();
                let _ = self.builder.build_call(self.ext("snprintf"), &[unsafe { self.builder.build_gep(self.ctx.i8_type(), cmd, &[off.as_basic_value().into_int_value()], "ncp3") }.unwrap().into(), rest2.into(), fmt3.as_pointer_value().into(), url.into()], "nco3").unwrap();
                let raw = self.gen_exec_piped(cmd);
                // 截出 status / body
                let mark = self.builder.build_global_string_ptr("===XL=", "ncmk").unwrap();
                let mp = self.builder.build_call(self.ext("strstr"), &[raw.into(), mark.as_pointer_value().into()], "ncmp").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let f2 = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let fnd = self.ctx.append_basic_block(f2, "ncf");
                let nf = self.ctx.append_basic_block(f2, "ncn");
                let mg2 = self.ctx.append_basic_block(f2, "ncm2");
                let found = self.builder.build_is_not_null(mp, "ncfs").unwrap();
                let _ = self.builder.build_conditional_branch(found, fnd, nf);
                self.builder.position_at_end(fnd);
                let spd = unsafe { self.builder.build_gep(self.ctx.i8_type(), mp, &[i64t.const_int(6, false)], "ncsp") }.unwrap();
                let code = self.builder.build_call(self.ext("atoi"), &[spd.into()], "ncco").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                // 截断：marker 处置 NUL；marker 前若为 '\n'（-w 格式自带）一并截掉
                let _ = self.builder.build_store(mp, self.ctx.i8_type().const_int(0, false));
                let at0 = self.builder.build_int_compare(inkwell::IntPredicate::EQ, self.builder.build_ptr_to_int(mp, i64t, "ncpi").unwrap(), i64t.const_int(0, false), "ncz").unwrap();
                let f3 = self.builder.get_insert_block().unwrap().get_parent().unwrap();
                let ckb = self.ctx.append_basic_block(f3, "ncck");
                let skb = self.ctx.append_basic_block(f3, "ncsk");
                let _ = self.builder.build_conditional_branch(at0, skb, ckb);
                self.builder.position_at_end(ckb);
                let prev = self.builder.build_load(self.ctx.i8_type(), unsafe { self.builder.build_gep(self.ctx.i8_type(), mp, &[i64t.const_int((-1i64) as u64, false)], "ncpv") }.unwrap(), "ncpl").unwrap().into_int_value();
                let isnl = self.builder.build_int_compare(inkwell::IntPredicate::EQ, prev, self.ctx.i8_type().const_int(10, false), "ncnl").unwrap();
                let trun = self.builder.build_select(isnl, i64t.const_int((-1i64) as u64, false), i64t.const_int(0, false), "ncts").unwrap().into_int_value();
                let tpend = unsafe { self.builder.build_gep(self.ctx.i8_type(), mp, &[trun], "nctp") }.unwrap();
                let _ = self.builder.build_store(tpend, self.ctx.i8_type().const_int(0, false));
                let _ = self.builder.build_unconditional_branch(skb);
                self.builder.position_at_end(skb);
                let _ = self.builder.build_unconditional_branch(mg2);
                self.builder.position_at_end(nf);
                let _ = self.builder.build_unconditional_branch(mg2);
                self.builder.position_at_end(mg2);
                let stphi = self.builder.build_phi(i32t, "ncst").unwrap();
                stphi.add_incoming(&[(&code, skb), (&c0, nf)]);
                // 字典 {status: int, body: str}（容量 4，16B 头 + 4×40B 槽位，对标 win_next）
                let bytes = i64t.const_int(16 + 40 * 4, false);
                let dbuf = self.builder.build_call(self.malloc, &[bytes.into()], "ncd").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let db = self.builder.build_pointer_cast(dbuf, i64t.ptr_type(inkwell::AddressSpace::from(0)), "ncdc").unwrap();
                let _ = self.builder.build_store(db, i64t.const_int(0, false));
                let capv = unsafe { self.builder.build_gep(i64t, db, &[i64t.const_int(1, false)], "ncdc2") }.unwrap();
                let _ = self.builder.build_store(capv, i64t.const_int(4, false));
                let slots = unsafe { self.builder.build_gep(self.ctx.i8_type(), dbuf, &[i64t.const_int(16, false)], "ncds") }.unwrap();
                let kpp = i8pt.ptr_type(inkwell::AddressSpace::from(0)).ptr_type(inkwell::AddressSpace::from(0));
                let k1 = self.builder.build_global_string_ptr("status", "ncdk1").unwrap();
                let sp0 = unsafe { self.builder.build_gep(self.ctx.i8_type(), slots, &[i64t.const_int(0, false)], "ncds0") }.unwrap();
                let _ = self.builder.build_store(self.builder.build_pointer_cast(sp0, kpp, "ncdkp0").unwrap(), k1.as_pointer_value());
                let vp0 = unsafe { self.builder.build_gep(self.ctx.i8_type(), sp0, &[i64t.const_int(8, false)], "ncdv0") }.unwrap();
                let vx0 = self.builder.build_pointer_cast(vp0, self.xval_ptr(), "ncdvx0").unwrap();
                self.set_i64_rt(vx0, self.builder.build_int_s_extend(stphi.as_basic_value().into_int_value(), i64t, "ncsx").unwrap());
                let _ = self.builder.build_store(db, i64t.const_int(1, false));
                let k2 = self.builder.build_global_string_ptr("body", "ncdk2").unwrap();
                let sp1 = unsafe { self.builder.build_gep(self.ctx.i8_type(), slots, &[i64t.const_int(40, false)], "ncds1") }.unwrap();
                let _ = self.builder.build_store(self.builder.build_pointer_cast(sp1, kpp, "ncdkp1").unwrap(), k2.as_pointer_value());
                let vp1 = unsafe { self.builder.build_gep(self.ctx.i8_type(), sp1, &[i64t.const_int(8, false)], "ncdv1") }.unwrap();
                let vx1 = self.builder.build_pointer_cast(vp1, self.xval_ptr(), "ncdvx1").unwrap();
                self.set_str_ptr(vx1, raw);
                let _ = self.builder.build_store(db, i64t.const_int(2, false));
                self.set_dict(slot, dbuf);
            }
            "net_download" => {
                // curl -o 直接落盘，-w %{http_code} 输出状态码（对标解释器 net_download）
                let e1 = self.gen_expr(&args[0])?;
                let url = self.load_p(e1);
                let e2 = self.gen_expr(&args[1])?;
                let path = self.load_p(e2);
                let cmd = self.builder.build_call(self.malloc, &[i64t.const_int(1 << 20, false).into()], "ndc").unwrap().try_as_basic_value().unwrap_basic().into_pointer_value();
                let fmt = self.builder.build_global_string_ptr("curl -s -S -L --noproxy * -A xlang/0.4 -o %s -w %{http_code} %s", "ndf").unwrap();
                let _ = self.builder.build_call(self.ext("snprintf"), &[cmd.into(), i64t.const_int(1 << 20, false).into(), fmt.as_pointer_value().into(), path.into(), url.into()], "ndo").unwrap();
                let out = self.gen_exec_piped(cmd);
                let code = self.builder.build_call(self.ext("atoi"), &[out.into()], "ndat").unwrap().try_as_basic_value().unwrap_basic().into_int_value();
                self.set_i64_rt(slot, self.builder.build_int_s_extend(code, i64t, "ndx").unwrap());
            }
            _ => return Err(format!("内建 {} 尚未在 LLVM 后端实现", name)),
        }
        let _ = cm1;
        Ok(())
    }
}

// ===== TideFlow 静态潮汐：编译期逃逸分析 =====

/// codegen 是否启用 static 潮汐模式（编译期环境变量，进程内缓存）
pub fn tide_codegen_static() -> bool {
    static M: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *M.get_or_init(|| {
        std::env::var("XLANG_TIDE_MODE")
            .map(|m| m.trim().eq_ignore_ascii_case("static"))
            .unwrap_or(false)
    })
}

/// 表达式是否提及某变量名（保守递归）
fn tide_expr_mentions(e: &crate::Expr, name: &str) -> bool {
    use crate::Expr;
    match e {
        Expr::Array(items, _) => items.iter().any(|x| tide_expr_mentions(x, name)),
        Expr::Index(a, i, _) => tide_expr_mentions(a, name) || tide_expr_mentions(i, name),
        Expr::BinOp(a, _, b, _) => tide_expr_mentions(a, name) || tide_expr_mentions(b, name),
        Expr::Call(cn, args, _) => cn == name || args.iter().any(|x| tide_expr_mentions(x, name)),
        Expr::Assign(_, v, _) => tide_expr_mentions(v, name),
        Expr::IndexAssign(a, i, v, _) => tide_expr_mentions(a, name) || tide_expr_mentions(i, name) || tide_expr_mentions(v, name),
        Expr::Member(o, _, _) | Expr::PrivateMember(o, _, _) => tide_expr_mentions(o, name),
        Expr::MemberAssign(o, _, v, _) | Expr::PrivateMemberAssign(o, _, v, _) => tide_expr_mentions(o, name) || tide_expr_mentions(v, name),
        Expr::MethodCall(o, _, args, _) => tide_expr_mentions(o, name) || args.iter().any(|x| tide_expr_mentions(x, name)),
        Expr::Match(sub, arms, _) => tide_expr_mentions(sub, name) || arms.iter().any(|(_, x)| tide_expr_mentions(x, name)),
        Expr::Range(a, b, _) => tide_expr_mentions(a, name) || tide_expr_mentions(b, name),
        Expr::Cast(x, _, _) | Expr::Neg(x, _) | Expr::Not(x, _) | Expr::BitNot(x, _) => tide_expr_mentions(x, name),
        Expr::Lambda(_, _) => true, // 保守：闭包捕获一律视为逃逸
        _ => false,
    }
}

/// 语句遍历：收集 tide 块内 let 声明，并检测逃逸路径
fn tide_stmt_scan(stmts: &[crate::Stmt], locals: &mut Vec<(String, u32)>, escapes: &mut Vec<(String, String)>) {
    use crate::Stmt;
    for s in stmts {
        match s {
            Stmt::TideBlock(body, _) => {
                for st in body {
                    if let Stmt::Let(n, _, ln) = st { locals.push((crate::interner().lookup(*n), *ln)); }
                }
                tide_stmt_scan(body, locals, escapes);
            }
            Stmt::Scope(body, _) | Stmt::UnsafeBlock(body, _) => tide_stmt_scan(body, locals, escapes),
            Stmt::If(_, tb, elifs, eb, _) => {
                tide_stmt_scan(tb, locals, escapes);
                for (_, b) in elifs { tide_stmt_scan(b, locals, escapes); }
                tide_stmt_scan(eb, locals, escapes);
            }
            Stmt::While(_, b, _) | Stmt::For(_, _, _, b, _) => tide_stmt_scan(b, locals, escapes),
            Stmt::Try { body, handler, .. } => { tide_stmt_scan(body, locals, escapes); tide_stmt_scan(handler, locals, escapes); }
            // 逃逸路径：return 带出
            Stmt::Return(Some(e), _) => {
                for (n, _) in locals.iter() {
                    if tide_expr_mentions(e, n) { escapes.push((n.clone(), "return 带出".to_string())); }
                }
            }
            _ => {}
        }
    }
}

/// 逃逸分析报告：tide 块内哪些变量逃逸（需编译期安置到高/中潮级），哪些留帧内（bump+落潮 O(1)）
fn tide_escape_report(fname: &str, body: &[crate::Stmt]) {
    if !tide_codegen_static() { return; }
    if std::env::var("XLANG_TIDE_DEBUG").is_err() { return; }
    let mut locals: Vec<(String, u32)> = Vec::new();
    let mut escapes: Vec<(String, String)> = Vec::new();
    tide_stmt_scan(body, &mut locals, &mut escapes);
    if locals.is_empty() { return; }
    eprintln!("[tide-escape] fn {}:", fname);
    for (n, ln) in &locals {
        match escapes.iter().find(|(en, _)| en == n) {
            Some((_, via)) => eprintln!("  [escaped]     {} (line {}) — {}，编译期安置到高/中潮级", n, ln, via),
            None => eprintln!("  [frame-local] {} (line {}) — 留低潮帧 bump，落潮 O(1) 回收", n, ln),
        }
    }
}

// ==================== 惰性导入：可达性名字扫描 ====================
// 收集语句/表达式中的调用名与标识符名（保守超集），供可达性闭包解析模块函数
fn lazy_scan_stmt(st: &Stmt, out: &mut Vec<String>) {
    match st {
        Stmt::Let(_, e, _) | Stmt::Const(_, e, _) | Stmt::Expr(e, _) => lazy_scan_expr(e, out),
        Stmt::FnDef(_, _, _, body, _, _) => { for x in body { lazy_scan_stmt(x, out); } }
        Stmt::If(c, t, el, els, _) => {
            lazy_scan_expr(c, out);
            for x in t { lazy_scan_stmt(x, out); }
            for (c2, b) in el { lazy_scan_expr(c2, out); for x in b { lazy_scan_stmt(x, out); } }
            for x in els { lazy_scan_stmt(x, out); }
        }
        Stmt::While(c, b, _) => { lazy_scan_expr(c, out); for x in b { lazy_scan_stmt(x, out); } }
        Stmt::For(_, s2, e, b, _) => { lazy_scan_expr(s2, out); lazy_scan_expr(e, out); for x in b { lazy_scan_stmt(x, out); } }
        Stmt::Print(a, _) => { for x in a { lazy_scan_expr(x, out); } }
        Stmt::Return(e, _) => { if let Some(x) = e { lazy_scan_expr(x, out); } }
        Stmt::Yield(e, _) => lazy_scan_expr(e, out),
        Stmt::Throw(e, _) => lazy_scan_expr(e, out),
        Stmt::Try { body, handler, .. } => { for x in body { lazy_scan_stmt(x, out); } for x in handler { lazy_scan_stmt(x, out); } }
        Stmt::UnsafeBlock(b, _) | Stmt::Scope(b, _) | Stmt::TideBlock(b, _) => { for x in b { lazy_scan_stmt(x, out); } }
        Stmt::Class(def, _) => {
            if let Some(f) = &def.constructor { for x in &f.body { lazy_scan_stmt(x, out); } }
            for (_, f) in &def.methods { for x in &f.body { lazy_scan_stmt(x, out); } }
            for (_, f) in &def.statics { for x in &f.body { lazy_scan_stmt(x, out); } }
        }
        _ => {}
    }
}

fn lazy_scan_expr(e: &Expr, out: &mut Vec<String>) {
    match e {
        Expr::Number(..) | Expr::Int64(..) | Expr::Float(..) | Expr::String(..) | Expr::RawString(..)
        | Expr::Bool(..) | Expr::Null(_) => {}
        Expr::Ident(id, _) | Expr::Move(id, _) => out.push(interner().lookup(*id)),
        Expr::Call(n, args, _) => {
            out.push(n.clone());
            // new("Cls")：字符串参数是类名，同样计入可达性
            if n == "new" {
                if let Some(Expr::RawString(s, _)) = args.first() { out.push(s.clone()); }
            }
            for a in args { lazy_scan_expr(a, out); }
        }
        Expr::Array(els, _) => { for x in els { lazy_scan_expr(x, out); } }
        Expr::Dict(pairs, _) => { for (_, x) in pairs { lazy_scan_expr(x, out); } }
        Expr::Index(a, i, _) => { lazy_scan_expr(a, out); lazy_scan_expr(i, out); }
        Expr::BinOp(a, _, b, _) | Expr::Range(a, b, _) => { lazy_scan_expr(a, out); lazy_scan_expr(b, out); }
        Expr::Assign(id, v, _) => { out.push(interner().lookup(*id)); lazy_scan_expr(v, out); }
        Expr::IndexAssign(a, i, v, _) => { lazy_scan_expr(a, out); lazy_scan_expr(i, out); lazy_scan_expr(v, out); }
        Expr::AddrOf(x, _) | Expr::RawAddr(x, _) | Expr::Deref(x, _) | Expr::Neg(x, _) | Expr::Not(x, _)
        | Expr::BitNot(x, _) | Expr::Cast(x, _, _) | Expr::WeakRef(x, _) | Expr::AddrOfMut(x, _)
        | Expr::Anchor(x, _, _) => lazy_scan_expr(x, out),
        Expr::DerefAssign(a, v, _) => { lazy_scan_expr(a, out); lazy_scan_expr(v, out); }
        Expr::Member(o, _, _) | Expr::PrivateMember(o, _, _) => lazy_scan_expr(o, out),
        Expr::MemberAssign(o, _, v, _) | Expr::PrivateMemberAssign(o, _, v, _) => { lazy_scan_expr(o, out); lazy_scan_expr(v, out); }
        Expr::MethodCall(o, m, args, _) => {
            out.push(interner().lookup(*m));
            lazy_scan_expr(o, out);
            for a in args { lazy_scan_expr(a, out); }
        }
        Expr::Lambda(f, _) => { for x in &f.body { lazy_scan_stmt(x, out); } }
        Expr::Match(sj, arms, _) => { lazy_scan_expr(sj, out); for (_, x) in arms { lazy_scan_expr(x, out); } }
        Expr::NewArena(_, cname, args, _) => {
            // new(mem) Cls()：类名本身是可达性引用（与 Call("Cls") 等价）
            out.push(cname.clone());
            for a in args { lazy_scan_expr(a, out); }
        }
    }
}

/// 解析一个名字为模块函数符号并加入工作队列；返回是否新增
fn lazy_add(
    g: &Gen,
    n: &str,
    cm: &str,
    index: &HashMap<String, (String, Vec<String>, Vec<Stmt>)>,
    selected: &mut HashSet<String>,
    queue: &mut Vec<(String, String, Vec<String>, Vec<Stmt>)>,
) {
    // 1) mod_names：全名（dotted）或裸键（与 gen 期解析一致）
    let mut hit: Option<(String, Vec<String>, Vec<Stmt>, String)> = None;
    if let Some(s) = g.mod_names.get(n) {
        if let Some((cm, p, b)) = index.get(s) {
            hit = Some((s.clone(), p.clone(), b.clone(), cm.clone()));
        }
    }
    // 2) 模块内裸名 + cur_mod 前缀
    if hit.is_none() && !cm.is_empty() {
        if let Some(s) = g.mod_names.get(&format!("{}::{}", cm, n)) {
            if let Some((cm2, p, b)) = index.get(s) {
                hit = Some((s.clone(), p.clone(), b.clone(), cm2.clone()));
            }
        }
    }
    // 3) 类静态方法：全名 = 模块路径::类名::方法名（静态方法符号在 mcs 阶段才注册，此处直接算）
    if hit.is_none() {
        if let Some(idx) = n.rfind("::") {
            let (cls_path, meth) = n.split_at(idx);
            let meth = &meth[2..];
            'outer: for (mp, clist) in g.mod_classes.iter() {
                for def in clist {
                    if cls_path == format!("{}::{}", mp, def.name) {
                        if let Some((_, f)) = def.statics.iter().find(|(k, _)| interner().lookup(**k) == meth) {
                            let ckey = format!("{}::{}", mp, def.name);
                            let sym = format!("cls__{}__{}", ckey.replace("::", "__"), meth);
                            hit = Some((sym, f.params.clone(), f.body.clone(), mp.clone()));
                            break 'outer;
                        }                    }
                }
            }
        }
    }
    if let Some((sym, params, body, cm2)) = hit {
        if selected.insert(sym.clone()) {
            queue.push((cm2, sym, params, body));
        }
    }
}

/// 解析类名为模块类并选中（构造器+方法体进入闭包扫描队列）；子类实例化沿继承链连父类一起选中
/// （super(...) 与方法链查找会引用父类符号，父类不生成则链接期 undefined reference）
fn lazy_add_class(
    g: &Gen,
    n: &str,
    selected_classes: &mut HashSet<String>,
    queue: &mut Vec<(String, String, Vec<String>, Vec<Stmt>)>,
) {
    // 定位类：短名或全路径（模块::类）
    let locate = |g: &Gen, name: &str| -> Option<(String, String)> {
        if name.is_empty() { return None; }
        for (mp, clist) in g.mod_classes.iter() {
            for d in clist {
                if d.name == name || (name.contains("::") && name == format!("{}::{}", mp, d.name)) {
                    return Some((mp.clone(), d.name.clone()));
                }
            }
        }
        None
    };
    let Some((mp, cname)) = locate(g, n) else { return; };
    let mut cur: Option<(String, String)> = Some((mp, cname));
    while let Some((mp, cn)) = cur {
        let ckey = format!("{}::{}", mp, cn);
        if !selected_classes.insert(ckey.clone()) { break; }
        let clist = match g.mod_classes.get(&mp) { Some(c) => c, None => break };
        let Some(d) = clist.iter().find(|d| d.name == cn) else { break };
        let mut bodies: Vec<(String, Vec<String>, Vec<Stmt>)> = Vec::new();
        if let Some(f) = &d.constructor { bodies.push((f.name.clone(), f.params.clone(), f.body.clone())); }
        for (k, f) in &d.methods { bodies.push((interner().lookup(*k).to_string(), f.params.clone(), f.body.clone())); }
        for (mname, params, body) in bodies {
            let sym = format!("cls__{}__{}", ckey.replace("::", "__"), mname);
            queue.push((mp.clone(), sym, params, body));
        }
        cur = locate(g, d.superclass.as_deref().unwrap_or(""));
    }
}
