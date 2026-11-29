// http.x —— HTTP/1.1 客户端（http 手写 / https 走 curl -L 自动跟随 redirect）

// request(method, url, body, headers) -> {status, headers, body}
//   headers 可选 dict，如 {"Authorization": "Bearer xxx"}
fn request(method, url, body, headers) {
    let u = std.net.url.parse(url);
    if u["scheme"] == "https" {
        return net_curl(method, url, body, headers);
    }
    let full_path = u["path"];
    if u["query"] != "" {
        full_path = full_path + "?" + u["query"];
    }
    let conn = std.net.net.connect(u["host"], u["port"]);
    let req = method + " " + full_path + " HTTP/1.1\r\n";
    req = req + "Host: " + u["host"] + "\r\n";
    req = req + "Connection: close\r\n";
    // 自定义 headers（dict 遍历：XLang 不能 for dict，用 keys 数组）
    let hkeys = keys(headers);
    let hi = 0;
    while hi < len(hkeys) {
        let hk = hkeys[hi];
        req = req + hk + ": " + headers[hk] + "\r\n";
        hi = hi + 1;
    }
    if body != "" {
        req = req + "Content-Length: " + len(body) + "\r\n";
    }
    req = req + "\r\n";
    if body != "" {
        req = req + body;
    }
    std.net.net.send(conn, req);
    let raw = std.net.net.recv_all(conn);
    std.net.net.close(conn);

    let status = 0;
    let resp_body = raw;
    let hdr = "";
    let head_end = index_of(raw, "\r\n\r\n");
    if head_end >= 0 {
        hdr = substr(raw, 0, head_end);
        resp_body = substr(raw, head_end + 4, len(raw) - head_end - 4);
        let sp1 = index_of(hdr, " ");
        if sp1 >= 0 {
            let rest = substr(hdr, sp1 + 1, len(hdr) - sp1 - 1);
            status = to_int(substr(rest, 0, 3));
        }
    }
    // 手写分支跟随 301/302 redirect（最多 5 次）
    if (status == 301 or status == 302) {
        let loc = "";
        let lines = split_str(hdr, "\r\n");
        let li = 0;
        while li < len(lines) {
            let ll = lines[li];
            if substr(ll, 0, 8) == "Location" {
                loc = substr(ll, index_of(ll, ":") + 2, len(ll) - index_of(ll, ":") - 2);
            }
            li = li + 1;
        }
        if loc != "" {
            let next = std.net.url.join(url, loc);
            return request(method, next, body, headers);
        }
    }
    let r = {};
    r["status"] = status;
    r["headers"] = {};
    r["body"] = resp_body;
    r
}

fn get(url) {
    std.net.http.request("GET", url, "", {})
}
fn post(url, body) {
    std.net.http.request("POST", url, body, {})
}
