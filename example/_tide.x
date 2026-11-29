// TideFlow 潮汐内存模型测试
// 1. 默认低潮区：局部对象随作用域回收
fn make_user(name) {
    let u = { "name": name, "hp": 100 };
    return u;    // 返回值自动"漂浮"到调用者帧（Rc 语义天然安全）
}

fn main() {
    // watermark: 顶层潮帧深度
    print("wm_top", watermark());

    // anchor(mid) 在函数内锚定：函数返回后随调用链回退回收
    let g = global_session();
    print("mid_ok", g);

    // anchor(high)：全局锚定，程序退出才释放
    let cfg = anchor(high) { "db": "x.db", "pool": 10 };
    print("cfg", cfg["db"]);

    // drift 透明标注
    let d = drift [1, 2, 3];
    print("drift", d);

    // tide 块：块内临时对象落潮回收，外部变量不受影响
    let total = 0;
    tide {
        let tmp = [1, 2, 3, 4, 5];
        let acc = { "sum": 0 };
        acc["sum"] = 15;
        total = acc["sum"];
        print("wm_in_tide", watermark());
    }
    print("tide_total", total);
    print("wm_after_tide", watermark());

    // ebb：手动落潮，清空当前帧局部
    let x = 42;
    print("wm_before_ebb", watermark());
    ebb;
    print("wm_after_ebb", watermark());

    // 循环潮帧：每轮 tide 块独立落潮，不堆积
    let sum = 0;
    for i from 0 to 5 {
        tide {
            let batch = [i, i * 2, i * 3];
            let s = batch[0] + batch[1] + batch[2];
            sum = sum + s;
        }
    }
    print("loop_sum", sum);

    // 跨帧漂浮：make_user 返回的对象安全使用
    let user = make_user("Tom");
    print("user", user["name"], user["hp"]);
    print("done", 1);
}

// anchor(mid) 测试：锚定对象在函数存活期外被引用时由 Rc 保活
fn global_session() {
    let s = anchor(mid) { "sid": 7 };
    return s;
}

main();
