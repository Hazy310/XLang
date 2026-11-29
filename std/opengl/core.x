// std.opengl/core.x —— GL 上下文、呈现与像素读取（opengl32.dll / gdi32.dll）
// 用法总览见 init 同级 core 头注释；典型序列：
//   if std.opengl.setup(win) != 1 { ...失败... }
//   std.opengl.clear_color(r,g,b); std.opengl.clear();
//   ... 绘制 ...（见 mat.x / draw.x）
//   std.opengl.swap();
// 调试利器：std.opengl.read_rgb(x, y) 读回一个像素（GL 坐标，左下角原点）——
//   无头环境下也能验证“画面上到底画没画出来”。
// 依赖：dl_call/dl_callf/nat_alloc/nat_set_i32/nat_get_i32。
// 注意：纯浮点 API 必须走 dl_callf（dl_call 会把 Float 位模式塞进整数槽）。

let opengl = 0;   // opengl32.dll 句柄
let gdi = 0;      // gdi32.dll 句柄
let user = 0;     // user32.dll 句柄
let hdc = 0;      // 窗口 DC（swap 必须用 setup 时同一个 DC——漏传是白屏经典原因）
let hrc = 0;      // GL 渲染上下文

// 常量（模块状态）
let QUADS = 7;        // GL_QUADS
let TRIANGLES = 4;    // GL_TRIANGLES
let PROJ = 5889;      // GL_PROJECTION   (0x1701)
let MODEL = 5888;     // GL_MODELVIEW    (0x1700)

// 内部：opengl32 导出函数地址
fn _sym(name) {
    return dl_sym(std.opengl.opengl, name);
}

// 内部：gdi32 导出函数地址
fn _gdi_sym(name) {
    return dl_sym(std.opengl.gdi, name);
}

// 初始化：像素格式 + wgl 上下文；成功返回 1，失败返回 0
fn setup(win) {
    if std.opengl.opengl == 0 {
        std.opengl.opengl = dl_open("opengl32.dll");
        std.opengl.gdi = dl_open("gdi32.dll");
        std.opengl.user = dl_open("user32.dll");
    }
    std.opengl.hdc = dl_call(dl_sym(std.opengl.user, "GetDC"), [win]);

    // PIXELFORMATDESCRIPTOR（40B）。XLang 无位运算/十六进制，一律十进制组合
    let pfd = nat_alloc(40);
    nat_set_i32(pfd, 0, 40 + 65536);            // nSize=40, nVersion=1
    nat_set_i32(pfd, 4, 37);                    // PFD_DRAW_TO_WINDOW|SUPPORT_OPENGL|DOUBLEBUFFER
    nat_set_i32(pfd, 8, 24 * 256);              // iPixelType=0(RGBA), cColorBits=24
    nat_set_i32(pfd, 20, 16 * 16777216);        // cDepthBits=16（byte23）
    let idx = dl_call(std.opengl._gdi_sym("ChoosePixelFormat"), [std.opengl.hdc, pfd]);
    if idx == 0 {
        return 0;
    }
    if dl_call(std.opengl._gdi_sym("SetPixelFormat"), [std.opengl.hdc, idx, pfd]) == 0 {
        return 0;
    }
    std.opengl.hrc = dl_call(std.opengl._sym("wglCreateContext"), [std.opengl.hdc]);
    if std.opengl.hrc == 0 {
        return 0;
    }
    if dl_call(std.opengl._sym("wglMakeCurrent"), [std.opengl.hdc, std.opengl.hrc]) == 0 {
        return 0;
    }
    return 1;
}

// 视口
fn viewport(x, y, w, h) {
    dl_call(std.opengl._sym("glViewport"), [x, y, w, h]);
}

// 呈现后备缓冲（双缓冲必须调用，否则永远白/蓝屏）
fn swap() {
    dl_call(std.opengl._gdi_sym("SwapBuffers"), [std.opengl.hdc]);
}

// 等待所有 GL 命令执行完（读像素前用）
fn finish() {
    dl_call(std.opengl._sym("glFinish"), []);
}

// 取 GL 错误码（0=无错；调试用）
fn get_error() {
    return dl_call(std.opengl._sym("glGetError"), []);
}

// 直接装载 4x4 矩阵（列主序 16 元素列表；m[12..14] 为平移分量）
// 这是模型视图变换的推荐方式：glTranslatef/glRotatef 的纯浮点 FFI 在本运行时
// 有"大数值参数不生效"的坑（小数值如 (0,0,-1) 正常），手算矩阵 + 指针装载最稳。
fn load_matrix(m) {
    let buf = nat_alloc(64);
    let i = 0;
    while i < 16 {
        nat_set_f32(buf, i * 4, m[i]);
        i = i + 1;
    }
    dl_call(std.opengl._sym("glLoadMatrixf"), [buf]);
}

// 读回当前矩阵栈（调试用）：pname 用 std.opengl.PROJ_MAT(5895) 或 MODEL_MAT(5894)
// 返回列主序 16 元素列表
fn get_mat(pname) {
    let buf = nat_alloc(64);
    dl_call(std.opengl._sym("glGetFloatv"), [pname, buf]);
    let r = [];
    let i = 0;
    while i < 16 {
        r = r + [nat_get_f32(buf, i * 4)];
        i = i + 1;
    }
    return r;
}

// 读一个像素的 RGB（0-255 三元组；x,y 为 GL 坐标，左下角原点）
fn read_rgb(x, y) {
    let buf = nat_alloc(4);
    dl_call(std.opengl._sym("glReadPixels"), [x, y, 1, 1, 6407, 5121, buf]);   // GL_RGB, GL_UNSIGNED_BYTE
    let v = nat_get_i32(buf, 0);
    if v < 0 {
        v = v + 16777216;
    }
    return [v % 256, (v / 256) % 256, v / 65536];
}
