// std.physics —— 轻量 3D 物理：重力积分 / 跳跃冲量 / 高度图行走碰撞
// 面向体素/高度图世界（如 mc_gl.x）：长度单位 = 世界格，时间单位 = 帧。
// 用法：
//   let st = std.physics.fall(z, vz, g);          // 每帧积分一次
//   if st["landed"] == 1 { ... }                  // 落地
//   let v0 = std.physics.jump_impulse(h, g);      // 想跳 h 格高时的初速度
//   let np = std.physics.walk_slide(h_at_fn, x, y, dir, dist, max_step); // 高度图碰撞滑行
// 依赖：std.math.sqrt / std.math.sin / std.math.cos。

// 重力积分一步：z=离地高度，vz=垂直速度（向上为正），g=重力加速度（每帧）
// 返回 { z, vz, landed }；z 钳到 0，落地时 vz 清零、landed=1
fn fall(z, vz, g) {
    let nz = z + vz;
    let nvz = vz - g;
    let landed = 0;
    if nz <= 0.0 {
        nz = 0.0;
        nvz = 0.0;
        landed = 1;
    }
    return { "z": nz, "vz": nvz, "landed": landed };
}

// 跳跃冲量：希望离地最高 h 格时的初速度（v0^2 = 2·g·h，顶点 vz=0）
fn jump_impulse(h, g) {
    return std.math.sqrt(2.0 * g * h);
}

// 末速度：从静止下落 drop 格后命中地面的速度（可作落地伤害/音效强度）
fn impact_speed(drop, g) {
    if drop <= 0.0 {
        return 0.0;
    }
    return std.math.sqrt(2.0 * g * drop);
}

// 二维速度分解：dir 弧度，dist 距离 → [dx, dy]（世界平面）
fn move_vec(dir, dist) {
    return [std.math.cos(dir) * dist, std.math.sin(dir) * dist];
}

// 高度图碰撞滑行：从 (x,y) 想走到 (nx,ny)，feet_h 为脚底高度。
// floor_fn(tx, ty) 返回目标格地面高度（越界返回 0）。
// 规则：目标格地面高出 feet_h 超过 max_step（台阶上限）则挡住；
//       整体挡住时分别试 x / y 单轴滑行（贴墙走）。
// 返回 [x, y]（实际可达位置）。
fn walk_slide(floor_fn, x, y, nx, ny, feet_h, max_step) {
    if can_stand(floor_fn, nx, ny, feet_h, max_step) {
        return [nx, ny];
    }
    // x 轴滑行
    if can_stand(floor_fn, nx, y, feet_h, max_step) {
        return [nx, y];
    }
    // y 轴滑行
    if can_stand(floor_fn, x, ny, feet_h, max_step) {
        return [x, ny];
    }
    return [x, y];
}

// 内部：脚底 feet_h 的实体能否站在格 (gx, gy)（地面高出量不超过 max_step）
fn can_stand(floor_fn, gx, gy, feet_h, max_step) {
    let fh = floor_fn(to_int(gx), to_int(gy));
    if fh - feet_h > max_step {
        return 0;
    }
    return 1;
}
