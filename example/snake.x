// 贪吃蛇 使用 ucrtbase.dll (Win10/Win11)｜修复速度 + 控制台方正地图
import std.math;

fn take_arr(arr, n) {
    fn inner(a, idx) {
        if idx >= n or idx >= len(a) {
            return [];
        }
        let rest = inner(a, idx+1);
        return [ a[idx] ] + rest;
    }
    return inner(arr, 0);
}

fn main() {
    // 现代Windows: ucrtbase.dll
    let ucrt = dl_open("ucrtbase.dll");
    let kbhit = dl_sym(ucrt, "_kbhit");
    let getch = dl_sym(ucrt, "_getch");

    let width = 20;
    let height = 15;
    let snake = [[10, 7], [9,7], [8,7]];
    let dx = 1;
    let dy = 0;

    let food_x;
    let food_y;
    let score = 0;
    let game_over = false;

    fn spawn_food(w, h, snake_arr) {
        while true {
            // rand_int 若为双端包含语义会取到 w/h 本身（棋盘外一格，永远吃不到）——钳制到界内
            let fx = std.math.rand_int(0, w - 1);
            let fy = std.math.rand_int(0, h - 1);
            if fx < 0 { fx = 0; }
            if fx > w - 1 { fx = w - 1; }
            if fy < 0 { fy = 0; }
            if fy > h - 1 { fy = h - 1; }
            let collide = false;
            for seg in snake_arr {
                if seg[0]==fx and seg[1]==fy {
                    collide = true;
                    break;
                }
            }
            if !collide {
                return [fx, fy];
            }
        }
    }

    // 渲染：每个格子占2字符，控制台视觉正方形
    fn render(w, h, snake_arr, fx, fy, sc) {
        os.system("cls");
        print("==== XLang非阻塞贪吃蛇｜W A S D控制｜q退出｜分数:${sc} ====\n");
        for y in 0..h {
            let line = "";
            for x in 0..w {
                let is_head = false;
                let is_body = false;
                for idx in 0..len(snake_arr) {
                    let seg = snake_arr[idx];
                    if seg[0]==x and seg[1]==y {
                        if idx == 0 {
                            is_head = true;
                        } else {
                            is_body = true;
                        }
                    }
                }
                if is_head {
                    line = line + "@@";
                } elif is_body {
                    line = line + "OO";
                } elif x == fx and y == fy {
                    line = line + "**";
                } else {
                    line = line + "..";
                }
            }
            print(line + "\n");
        }
    }

    std.math.srand(12345);
    let food_init = spawn_food(width, height, snake);
    food_x = food_init[0];
    food_y = food_init[1];

    let frame_cnt = 0;
    let move_speed = 1080;   // 越大速度越慢

    if kbhit == null or getch == null {
        print("\n错误！加载 _kbhit / _getch 失败！\n");
        let _ = input();
        return;
    }

    while !game_over {
        let has_key = dl_call(kbhit, []);
        if has_key != 0 {
            let key = dl_call(getch, []);
            if key == 113 or key == 81 {
                break;
            }
            if (key == 87 or key ==119) and dy != 1 {
                dx = 0; dy = -1;
            } elif (key == 83 or key ==115) and dy != -1 {
                dx = 0; dy = 1;
            } elif (key == 65 or key ==97) and dx != 1 {
                dx = -1; dy = 0;
            } elif (key == 68 or key ==100) and dx != -1 {
                dx = 1; dy = 0;
            }
        }

        frame_cnt = frame_cnt + 1;
        if frame_cnt < move_speed {
            continue;
        }
        frame_cnt = 0;

        let head = snake[0];
        let nhx = head[0] + dx;
        let nhy = head[1] + dy;

        if nhx <0 or nhx >= width or nhy <0 or nhy >= height {
            game_over = true;
            break;
        }
        for seg_idx in 1..len(snake) {
            let seg = snake[seg_idx];
            if seg[0]==nhx and seg[1]==nhy {
                game_over = true;
                break;
            }
        }
        if game_over { break; }

        let temp_snake = [[nhx, nhy]] + snake;
        if nhx == food_x and nhy == food_y {
            score = score + 10;
            let fp = spawn_food(width, height, temp_snake);
            food_x = fp[0];
            food_y = fp[1];
            snake = temp_snake;
        } else {
            snake = take_arr(temp_snake, len(temp_snake)-1);
        }

        render(width, height, snake, food_x, food_y, score);
    }

    os.system("cls");
    print("\n======== GAME OVER ========\n");
    print("最终得分：${score}\n");
    print("按回车退出...");
    let _ = input();
}

main();