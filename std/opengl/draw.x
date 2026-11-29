// std.opengl/draw.x —— 即时模式几何图元与清屏/状态
// 典型：begin(QUADS) -> color3f -> vertex3i * 4 -> end()
// 立即模式无 VBO，适合脚本级小场景；大量面时建议逐面复用颜色状态减少调用。

// 清屏色（自动补 A=1）
fn clear_color(r, g, b) {
    dl_callf("ffff", std.opengl._sym("glClearColor"), [r, g, b, 1.0]);
}

// 清颜色 + 深度缓冲（16640 = COLOR_BUFFER_BIT | DEPTH_BUFFER_BIT）
fn clear() {
    dl_call(std.opengl._sym("glClear"), [16640]);
}

// 深度测试开关（1开 0关；开时顺带 glDepthFunc(GL_LESS)）
fn depth_test(on) {
    if on == 1 {
        dl_call(std.opengl._sym("glEnable"), [2929]);
        dl_call(std.opengl._sym("glDepthFunc"), [513]);
    } else {
        dl_call(std.opengl._sym("glDisable"), [2929]);
    }
}

// 开始图元（mode：std.opengl.QUADS / TRIANGLES）
fn begin(mode) {
    dl_call(std.opengl._sym("glBegin"), [mode]);
}

// 结束图元
fn end() {
    dl_call(std.opengl._sym("glEnd"), []);
}

// 当前颜色（f32 x3）
fn color3f(r, g, b) {
    dl_callf("fff", std.opengl._sym("glColor3f"), [r, g, b]);
}

// 整数顶点（体素世界友好：坐标直接用格点+高度）
fn vertex3i(x, y, z) {
    dl_call(std.opengl._sym("glVertex3i"), [x, y, z]);
}

// 浮点顶点
fn vertex3f(x, y, z) {
    dl_callf("fff", std.opengl._sym("glVertex3f"), [x, y, z]);
}

// ---- 组合图元 ----

// 竖直四边形（两个底点 z1/z2 可不同，顶点统一抬到 h；用于方块侧面）
fn side_quad(x1, y1, z1, x2, y2, z2, h, r, g, b) {
    std.opengl.begin(std.opengl.QUADS);
    std.opengl.color3f(r, g, b);
    std.opengl.vertex3i(x1, y1, z1);
    std.opengl.vertex3i(x2, y2, z2);
    std.opengl.vertex3i(x2, y2, h);
    std.opengl.vertex3i(x1, y1, h);
    std.opengl.end();
}

// 水平四边形（y=z 平面，即“顶面”）：四角 (x1,y1)-(x2,y2)，高度 h
fn top_quad(x1, y1, x2, y2, h, r, g, b) {
    std.opengl.begin(std.opengl.QUADS);
    std.opengl.color3f(r, g, b);
    std.opengl.vertex3i(x1, y1, h);
    std.opengl.vertex3i(x2, y1, h);
    std.opengl.vertex3i(x2, y2, h);
    std.opengl.vertex3i(x1, y2, h);
    std.opengl.end();
}
