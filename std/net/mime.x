// mime.x —— 扩展名 -> Content-Type（纯数据）

fn ext_of(path) {
    let dot = index_of(path, ".");
    if dot < 0 { return ""; }
    substr(path, dot + 1, len(path) - dot - 1)
}

fn of(ext) {
    if ext == "html" or ext == "htm" { return "text/html; charset=utf-8"; }
    if ext == "css" { return "text/css"; }
    if ext == "js" { return "application/javascript"; }
    if ext == "json" { return "application/json"; }
    if ext == "txt" { return "text/plain; charset=utf-8"; }
    if ext == "md" { return "text/markdown; charset=utf-8"; }
    if ext == "png" { return "image/png"; }
    if ext == "jpg" or ext == "jpeg" { return "image/jpeg"; }
    if ext == "gif" { return "image/gif"; }
    if ext == "svg" { return "image/svg+xml"; }
    if ext == "ico" { return "image/x-icon"; }
    if ext == "pdf" { return "application/pdf"; }
    if ext == "xml" { return "application/xml"; }
    if ext == "zip" { return "application/zip"; }
    return "application/octet-stream";
}
