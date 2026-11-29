// std.opengl/mat.x —— 矩阵管线（投影/模型视图/平移旋转/透视体）
// FPS 相机标准顺序（先平移后旋转，M = T * R）：
//   std.opengl.mat_model(); std.opengl.load_id();
//   std.opengl.translate_f(-cx, -cy, -cz);
//   std.opengl.rotate_f(-yaw * 57.29578, 0.0, 1.0, 0.0);
// 浮点参数走 dl_callf：'f'=f32（glRotatef/glTranslatef），'d'=f64（glFrustum）。

// 切到投影矩阵（GL_PROJECTION = 0x1701 = 5889；5888 是 GL_MODELVIEW，勿混）
fn mat_proj() {
    dl_call(std.opengl._sym("glMatrixMode"), [5889]);
}

// 切到模型视图矩阵（GL_MODELVIEW = 0x1700 = 5888）
fn mat_model() {
    dl_call(std.opengl._sym("glMatrixMode"), [5888]);
}

// 单位化当前矩阵
fn load_id() {
    dl_call(std.opengl._sym("glLoadIdentity"), []);
}

// 透视体。注意：glFrustum 参数是 GLdouble，dl_callf 的 'd' 打包实测产出坏矩阵
// （几何全被裁、无 GL 错误），故这里手搭列主序 frustum 矩阵用 glLoadMatrixf 装载。
// 作用于“当前矩阵”（调用前应 mat_proj + load_id）。
fn frustum(l, r, b, t, n, f) {
    let a = 2.0 * n / (r - l);
    let c = 2.0 * n / (t - b);
    let bb = (r + l) / (r - l);
    let dd = (t + b) / (t - b);
    let e = -(f + n) / (f - n);
    let ff = -2.0 * n * f / (f - n);
    std.opengl.load_matrix([a, 0.0, 0.0, 0.0,
                 0.0, c, 0.0, 0.0,
                 bb, dd, e, 0.0 - 1.0,
                 0.0, 0.0, ff, 0.0]);
}

// 旋转（角度制，绕轴 x/y/z）
fn rotate_f(a, x, y, z) {
    dl_callf("ffff", std.opengl._sym("glRotatef"), [a, x, y, z]);
}

// 平移
fn translate_f(x, y, z) {
    dl_callf("fff", std.opengl._sym("glTranslatef"), [x, y, z]);
}

// 缩放
fn scale_f(x, y, z) {
    dl_callf("fff", std.opengl._sym("glScalef"), [x, y, z]);
}
