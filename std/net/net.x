// net.x —— TCP/UDP 底层封装（对应 net_* 内置）

fn connect(host, port) {
    net_connect(host, port)
}
fn send(conn, data) {
    net_send(conn, data)
}
fn recv(conn, n) {
    net_recv(conn, n)
}
fn recv_all(conn) {
    net_recv_all(conn)
}
fn close(conn) {
    net_close(conn)
}
fn listen(port) {
    net_listen(port)
}
fn accept(l) {
    net_accept(l)
}
fn resolve(host) {
    net_resolve(host)
}
