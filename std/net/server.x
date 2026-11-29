// server.x —— HTTP 服务 + 网关（单线程阻塞，一次一连接）

// gateway(port, target_host, target_port)：原始 TCP 转发
fn gateway(port, target_host, target_port) {
    let l = std.net.net.listen(port);
    print("gateway : port " + port + " -> " + target_host + ":" + target_port);
    while true {
        let c = std.net.net.accept(l);
        let data = std.net.net.recv_all(c);
        if len(data) == 0 { std.net.net.close(c); continue; }
        let up = std.net.net.connect(target_host, target_port);
        std.net.net.send(up, data);
        let resp = std.net.net.recv_all(up);
        std.net.net.close(up);
        std.net.net.send(c, resp);
        std.net.net.close(c);
    }
}

// accept_req(l) -> [method, path, body, conn]（取一个待处理连接）
fn accept_req(l) {
    let c = std.net.net.accept(l);
    let raw = std.net.net.recv_all(c);
    let method = "";
    let path = "";
    let body = "";
    let sp = index_of(raw, " ");
    if sp >= 0 {
        method = substr(raw, 0, sp);
        let rest = substr(raw, sp + 1, len(raw) - sp - 1);
        let sp2 = index_of(rest, " ");
        if sp2 >= 0 { path = substr(rest, 0, sp2); }
    }
    let head_end = index_of(raw, "\r\n\r\n");
    if head_end >= 0 {
        body = substr(raw, head_end + 4, len(raw) - head_end - 4);
    }
    [method, path, body, c]
}

// respond(conn, status, content_type, body)：发 HTTP 响应并关闭
fn respond(conn, status, content_type, body) {
    let text = std.net.status_text(status);
    let raw = "HTTP/1.1 " + status + " " + text + "\r\n";
    raw = raw + "Content-Type: " + content_type + "\r\n";
    raw = raw + "Content-Length: " + len(body) + "\r\n";
    raw = raw + "Connection: close\r\n\r\n";
    raw = raw + body;
    std.net.net.send(conn, raw);
    std.net.net.close(conn);
}
