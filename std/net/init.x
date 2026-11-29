// init.x —— std/net 命名空间初始化（常量与状态文本）
let default_port = 80;
let default_https_port = 443;
let default_timeout_ms = 5000;

fn status_text(code) {
    if code == 200 { return "OK"; }
    if code == 201 { return "Created"; }
    if code == 301 { return "Moved Permanently"; }
    if code == 302 { return "Found"; }
    if code == 304 { return "Not Modified"; }
    if code == 400 { return "Bad Request"; }
    if code == 403 { return "Forbidden"; }
    if code == 404 { return "Not Found"; }
    if code == 500 { return "Internal Server Error"; }
    if code == 502 { return "Bad Gateway"; }
    return "Unknown";
}
