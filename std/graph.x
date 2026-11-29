// graph.x —— 图算法（std 根目录模块）
// 用法：import std.graph;
// graph 是一个邻接表表示的图（字典的字典，节点为字符串标签，边权为数字），例如：
// {
//     "A": {"B": 1, "C": 4},
//     "B": {"A": 1, "C": 2, "D": 5},
//     "C": {"A": 4, "B": 2, "D": 1},
//     "D": {"B": 5, "C": 1}
// }
// 提供：nodes dijkstra shortest_path bfs dfs connected_components reachable
//       edge_count reverse_graph in_degree uniform_grid
// 说明：dist 中不可达节点距离为 -1（图内无负权边时使用）

// 所有节点标签列表（keys 顺序不保证，仅用于遍历）
fn nodes(graph) {
    keys(graph)
}

// 字典成员判定：k 是否为 d 的键，返回 1/0
fn has_key(d, k) {
    let ks = keys(d);
    for i in 0..len(ks) {
        if ks[i] == k {
            return 1;
        }
    }
    0
}

// 邻接表边数（有向图按单向计）
fn edge_count(graph) {
    let ns = keys(graph);
    let c = 0;
    for i in 0..len(ns) {
        let nbrs = graph[ns[i]];
        c = c + len(keys(nbrs));
    }
    c
}

// Dijkstra 最短路：返回 {dist, prev}
// dist: {节点: 最短距离}，从 start 不可达为 -1；prev: {节点: 前驱}，start 的前驱为自身
fn dijkstra(graph, start) {
    let ns = keys(graph);
    let n = len(ns);
    let INF = 1000000000000000000.0;
    let dist = {};
    let prev = {};
    let done = {};
    for i in 0..n {
        dist[ns[i]] = -1.0;
        prev[ns[i]] = "";
        done[ns[i]] = 0;
    }
    let has_start = 0;
    for i in 0..n {
        if ns[i] == start {
            has_start = 1;
        }
    }
    if has_start == 0 {
        return { "dist": dist, "prev": prev };
    }
    dist[start] = 0.0;
    prev[start] = start;
    // 朴素选择式 Dijkstra（节点规模适中，免堆依赖）
    let iter = 0;
    while iter < n {
        // 选未定节点中 dist 最小者
        let u = "";
        let best = INF;
        for i in 0..n {
            let v = ns[i];
            if done[v] == 0 and dist[v] >= 0.0 and dist[v] < best {
                best = dist[v];
                u = v;
            }
        }
        if u == "" {
            iter = n;
        } else {
            done[u] = 1;
            let nbrs = graph[u];
            let wl = keys(nbrs);
            for j in 0..len(wl) {
                let v = wl[j];
                let nd = dist[u] + to_float(nbrs[v]);
                if dist[v] < 0.0 or nd < dist[v] {
                    dist[v] = nd;
                    prev[v] = u;
                }
            }
            iter = iter + 1;
        }
    }
    return { "dist": dist, "prev": prev };
}

// 最短路径节点序列：从 start 到 end（含两端），不可达返回 []
fn shortest_path(graph, start, end) {
    let r = std.graph.dijkstra(graph, start);
    let dist = r["dist"];
    let prev = r["prev"];
    if dist[end] < 0.0 {
        return [];
    }
    // 从 end 沿前驱回溯到 start
    let path = [];
    let cur = end;
    let guard = 0;
    while guard < 100000 {
        path = [cur] + path;
        if cur == start {
            return path;
        }
        cur = prev[cur];
        if cur == "" {
            return [];
        }
        guard = guard + 1;
    }
    []
}

// 广度优先遍历序（按跳数扩展；keys 顺序决定同层次序）
fn bfs(graph, start) {
    let ns = keys(graph);
    let visited = {};
    for i in 0..len(ns) {
        visited[ns[i]] = 0;
    }
    if std.graph.has_key(visited, start) == 0 {
        return [];
    }
    let order = [];
    let q = [start];
    visited[start] = 1;
    let head = 0;
    while head < len(q) {
        let u = q[head];
        head = head + 1;
        order = order + [u];
        let nbrs = graph[u];
        let wl = keys(nbrs);
        for j in 0..len(wl) {
            let v = wl[j];
            if visited[v] == 0 {
                visited[v] = 1;
                q = q + [v];
            }
        }
    }
    order
}

// 深度优先遍历序（递归实现）
fn dfs(graph, start) {
    let ns = keys(graph);
    let visited = {};
    for i in 0..len(ns) {
        visited[ns[i]] = 0;
    }
    if std.graph.has_key(visited, start) == 0 {
        return [];
    }
    let order = [];
    let go = fn(u) {
        visited[u] = 1;
        order = order + [u];
        let nbrs = graph[u];
        let wl = keys(nbrs);
        for j in 0..len(wl) {
            let v = wl[j];
            if visited[v] == 0 {
                go(v);
            }
        }
    };
    go(start);
    order
}

// 连通分量（无向视角）：返回分量标签数组的数组
fn connected_components(graph) {
    let ns = keys(graph);
    let visited = {};
    for i in 0..len(ns) {
        visited[ns[i]] = 0;
    }
    let comps = [];
    for i in 0..len(ns) {
        let s = ns[i];
        if visited[s] == 0 {
            // 从 s 出发 BFS，沿途标记
            let comp = [];
            let q = [s];
            visited[s] = 1;
            let head = 0;
            while head < len(q) {
                let u = q[head];
                head = head + 1;
                comp = comp + [u];
                let nbrs = graph[u];
                let wl = keys(nbrs);
                for j in 0..len(wl) {
                    let v = wl[j];
                    if visited[v] == 0 {
                        visited[v] = 1;
                        q = q + [v];
                    }
                }
            }
            comps = comps + [comp];
        }
    }
    comps
}

// 可达性判定：从 start 能否到达 end，返回 1/0
fn reachable(graph, start, end) {
    let ns = keys(graph);
    let visited = {};
    for i in 0..len(ns) {
        visited[ns[i]] = 0;
    }
    if std.graph.has_key(visited, start) == 0 or std.graph.has_key(visited, end) == 0 {
        return 0;
    }
    let q = [start];
    visited[start] = 1;
    let head = 0;
    while head < len(q) {
        let u = q[head];
        head = head + 1;
        if u == end {
            return 1;
        }
        let nbrs = graph[u];
        let wl = keys(nbrs);
        for j in 0..len(wl) {
            let v = wl[j];
            if visited[v] == 0 {
                visited[v] = 1;
                q = q + [v];
            }
        }
    }
    0
}

// 反转有向图：每条边 u->v 变为 v->u（保留权值）
fn reverse_graph(graph) {
    let ns = keys(graph);
    let out = {};
    for i in 0..len(ns) {
        out[ns[i]] = {};
    }
    for i in 0..len(ns) {
        let u = ns[i];
        let nbrs = graph[u];
        let wl = keys(nbrs);
        for j in 0..len(wl) {
            let v = wl[j];
            // 嵌套下标赋值不支持：取出内层字典改完再回写
            let inner = out[v];
            inner[u] = nbrs[v];
            out[v] = inner;
        }
    }
    out
}

// 入度表：{节点: 入度}（无向图即邻接数）
fn in_degree(graph) {
    let ns = keys(graph);
    let deg = {};
    for i in 0..len(ns) {
        deg[ns[i]] = 0;
    }
    for i in 0..len(ns) {
        let nbrs = graph[ns[i]];
        let wl = keys(nbrs);
        for j in 0..len(wl) {
            let v = wl[j];
            deg[v] = deg[v] + 1;
        }
    }
    deg
}

// 均匀网格图：rows×cols 网格，四邻接，边权 w；节点标签 'r,c'
// 返回邻接表字典，可直接交给 dijkstra / bfs 等使用
fn uniform_grid(rows, cols, w) {
    let g = {};
    for r in 0..rows {
        for c in 0..cols {
            let u = to_str(r) + "," + to_str(c);
            let nbrs = {};
            // 上
            if r > 0 {
                nbrs[to_str(r - 1) + "," + to_str(c)] = w;
            }
            // 下
            if r < rows - 1 {
                nbrs[to_str(r + 1) + "," + to_str(c)] = w;
            }
            // 左
            if c > 0 {
                nbrs[to_str(r) + "," + to_str(c - 1)] = w;
            }
            // 右
            if c < cols - 1 {
                nbrs[to_str(r) + "," + to_str(c + 1)] = w;
            }
            g[u] = nbrs;
        }
    }
    g
}
