// 2048 终端版｜std.io 版：无阻塞键入统一走 std.io.read_key()
// WASD / 方向键移动，q 退出
import std.io;
import std.math;

// LCG 随机（codegen 无 std.math.rand_* 支持，纯 xlang 实现，双侧通用）
let rng_state = 1;
fn rnd(n) {
    // 溢出安全：先限幅再乘（解释器 debug 构建对 i32 溢出直接 panic）
    rng_state = (rng_state % 4759) * 65537 + 12345;
    let v = rng_state / 65536;
    if v < 0 {
        v = -v;
    }
    return v % n;
}

// 把一行（4 格数组）向左滑动合并，返回 [新行, 得分]
fn slide_line(l) {
    let a = [];
    for v in l {
        if v != 0 {
            a = a + [v];
        }
    }
    let out = [0, 0, 0, 0];
    let pos = 0;
    let sc = 0;
    let i = 0;
    while i < len(a) {
        if i + 1 < len(a) and a[i] == a[i+1] {
            out[pos] = a[i] * 2;
            sc = sc + a[i] * 2;
            i = i + 2;
        } else {
            out[pos] = a[i];
            i = i + 1;
        }
        pos = pos + 1;
    }
    return [out, sc];
}

// 按 base/stride 抽取一行的 4 个格子
fn take_line(g, base, stride) {
    let l = [];
    for i in 0..4 {
        l = l + [g[base + i * stride]];
    }
    return l;
}

// 把滑动结果写回棋盘（数组传参为值拷贝，返回新棋盘）
fn put_line(g, base, stride, l) {
    for i in 0..4 {
        g[base + i * stride] = l[i];
    }
    return g;
}

// dir: 0=左 1=右 2=上 3=下；返回 [棋盘, 得分, 是否移动]（数组传参为值拷贝，须返回新盘）
fn do_move(g, dir) {
    let gained = 0;
    let moved = false;
    for k in 0..4 {
        let base = 0;
        let stride = 1;
        if dir == 0 {
            base = k * 4;
            stride = 1;
        } elif dir == 1 {
            base = k * 4 + 3;
            stride = -1;
        } elif dir == 2 {
            base = k;
            stride = 4;
        } else {
            base = k + 12;
            stride = -4;
        }
        let line = take_line(g, base, stride);
        let res = slide_line(line);
        g = put_line(g, base, stride, res[0]);
        gained = gained + res[1];
        for i in 0..4 {
            if line[i] != res[0][i] {
                moved = true;
            }
        }
    }
    return [g, gained, moved];
}

// 随机生成一个 2（90%）或 4（10%）；返回新棋盘
fn spawn_tile(g) {
    let empties = [];
    for i in 0..16 {
        if g[i] == 0 {
            empties = empties + [i];
        }
    }
    if len(empties) == 0 {
        return g;
    }
    let idx = rnd(len(empties));
    let v = 2;
    if rnd(10) == 0 {
        v = 4;
    }
    g[empties[idx]] = v;
    return g;
}

// 还有无可走：有空格或存在相邻相等
fn can_move(g) {
    for i in 0..16 {
        if g[i] == 0 {
            return true;
        }
    }
    for y in 0..4 {
        for x in 0..4 {
            let v = g[y * 4 + x];
            if x < 3 and g[y * 4 + x + 1] == v {
                return true;
            }
            if y < 3 and g[(y+1) * 4 + x] == v {
                return true;
            }
        }
    }
    return false;
}

fn render(g, sc) {
    std.io.cls();
    print("==== XLang 2048 ｜WASD/方向键移动｜q退出｜分数:${sc} ====\n");
    print("+----+----+----+----+\n");
    for y in 0..4 {
        let line = "|";
        for x in 0..4 {
            let v = g[y * 4 + x];
            let s = "${v}";
            if v == 0 {
                s = "  .";
            }
            while len(s) < 4 {
                s = " " + s;
            }
            line = line + s + "|";
        }
        print(line + "\n");
        print("+----+----+----+----+\n");
    }
}

fn main() {
    let g = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    rng_state = now() -> i32;
    if rng_state < 0 {
        rng_state = -rng_state;
    }
    if rng_state == 0 {
        rng_state = 1;
    }
    let score = 0;
    g = spawn_tile(g);
    g = spawn_tile(g);
    render(g, score);

    let running = true;
    while running {
        let key = std.io.read_key();
        if key != -1 {
            let dir = -1;
            if key == 8 {
                break;
            }
            // read_key 规范化：1=左 2=右 3=上 4=下
            if key == 1 {
                dir = 0;
            } elif key == 2 {
                dir = 1;
            } elif key == 3 {
                dir = 2;
            } elif key == 4 {
                dir = 3;
            }
            if dir >= 0 {
                let r = do_move(g, dir);
                g = r[0];
                if r[2] {
                    score = score + r[1];
                    g = spawn_tile(g);
                    render(g, score);
                    if !can_move(g) {
                        running = false;
                    }
                }
            }
        }
    }

    os.system("cls");
    print("\n======== GAME OVER ========\n");
    print("最终得分：${score}\n");
    print("按回车退出...");
    let _ = input();
}

main();
