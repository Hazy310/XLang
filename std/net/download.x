// download.x —— 一行下载（curl -o 落盘，大文件友好）

// wget(url, path) -> HTTP status code
fn wget(url, path) {
    net_download(url, path)
}
