// xml.x —— XML 解析与查询（std 根目录模块，纯 XLang 实现）
// 用法：import std.xml;
//   std.xml.parse(text)        -> 节点树 {tag, attrs, children, text}
//   std.xml.find(node, tag)    -> 第一个指定 tag 的子孙节点（找不到返回 ""）
//   std.xml.find_all(node, tag)-> 所有指定 tag 的子孙节点数组
//   std.xml.attr(node, name)   -> 属性值（无则返回 ""）
//   std.xml.text(node)         -> 节点及其子孙的累积文本
//   std.xml.escape(s) / unescape(s) -> 实体转义/还原（&lt; &gt; &amp; &quot; &apos; &#...;）
//   std.xml.load_file(path)    -> 读文件并解析
// 支持子集：元素/属性/文本、自闭合 <tag/>、注释 <!-- -->、
//           XML 声明 <?xml ...?> 与处理指令、CDATA <![CDATA[...]]>
// 注意：内置 index_of 按字节、substr 按字符，含中文时错位；
//       本模块结构定位一律用逐字符扫描（_find_c/_find_sub），中文安全

// 内部：从 start（字符下标）起找单字符 ch，返回字符下标，找不到 -1
fn _find_c(s, start, ch) {
    let i = start;
    let n = len(s);
    while i < n {
        if substr(s, i, 1) == ch {
            return i;
        }
        i = i + 1;
    }
    -1
}

// 内部：从 start（字符下标）起找子串 sub（ASCII 常量，字节数=字符数）
fn _find_sub(s, start, sub) {
    let k = len(sub);
    let n = len(s);
    let i = start;
    while i + k <= n {
        if substr(s, i, k) == sub {
            return i;
        }
        i = i + 1;
    }
    -1
}

// 转义（序列化文本用）
fn escape(s) {
    let out = "";
    let i = 0;
    let n = len(s);
    while i < n {
        let c = substr(s, i, 1);
        if c == "<" { out = out + "&lt;"; }
        elif c == ">" { out = out + "&gt;"; }
        elif c == "&" { out = out + "&amp;"; }
        elif c == "\"" { out = out + "&quot;"; }
        elif c == "'" { out = out + "&apos;"; }
        else { out = out + c; }
        i = i + 1;
    }
    out
}

// 还原实体（&lt; &gt; &amp; &quot; &apos; &#NNN; &#xHHHH;）
fn unescape(s) {
    let out = "";
    let i = 0;
    let n = len(s);
    while i < n {
        let c = substr(s, i, 1);
        if c == "&" {
            let semi = std.xml._find_c(s, i + 1, ";");
            if semi > i + 1 {
                let ent = substr(s, i + 1, semi - i - 1);
                if ent == "lt" { out = out + "<"; i = semi + 1; continue; }
                if ent == "gt" { out = out + ">"; i = semi + 1; continue; }
                if ent == "amp" { out = out + "&"; i = semi + 1; continue; }
                if ent == "quot" { out = out + "\""; i = semi + 1; continue; }
                if ent == "apos" { out = out + "'"; i = semi + 1; continue; }
                if substr(ent, 0, 1) == "#" {
                    // 数字字符引用 &#65; / &#x41;
                    let cp = 0;
                    if len(ent) > 1 and (substr(ent, 1, 1) == "x" or substr(ent, 1, 1) == "X") {
                        let k = 2;
                        while k < len(ent) {
                            let hv = std.xml._hex_val(substr(ent, k, 1));
                            if hv < 0 { break; }
                            cp = cp * 16 + hv;
                            k = k + 1;
                        }
                    } else {
                        let k = 1;
                        while k < len(ent) {
                            let d = index_of("0123456789", substr(ent, k, 1));
                            if d < 0 { break; }
                            cp = cp * 10 + d;
                            k = k + 1;
                        }
                    }
                    out = out + chr(cp);
                    i = semi + 1;
                    continue;
                }
            }
        }
        out = out + c;
        i = i + 1;
    }
    out
}

// 内部：十六进制字符 -> 0~15，非法 -1
fn _hex_val(c) {
    let v = index_of("0123456789abcdef", c);
    if v < 0 {
        v = index_of("ABCDEF", c);
        if v < 0 { return -1; }
        return v + 10;
    }
    v
}

// 内部：去除两端空白
fn _trim(s) {
    let a = 0;
    let n = len(s);
    while a < n {
        let c = substr(s, a, 1);
        if c == " " or c == "\t" or c == "\r" or c == "\n" {
            a = a + 1;
        } else {
            break;
        }
    }
    let b = n - 1;
    while b >= a {
        let c = substr(s, b, 1);
        if c == " " or c == "\t" or c == "\r" or c == "\n" {
            b = b - 1;
        } else {
            break;
        }
    }
    if b < a {
        return "";
    }
    substr(s, a, b - a + 1)
}

// 内部：解析标签头（tag 名 + 属性；head 不含 < >，不含结尾 /）
fn _parse_head(head) {
    let name = "";
    let attrs = {};
    let n = len(head);
    let i = 0;
    while i < n and substr(head, i, 1) != " " and substr(head, i, 1) != "\t" {
        name = name + substr(head, i, 1);
        i = i + 1;
    }
    // 逐个属性：k = "v" / k = 'v' / k = 裸值 / 单独 k
    while i < n {
        let c = substr(head, i, 1);
        if c == " " or c == "\t" or c == "=" {
            i = i + 1;
            continue;
        }
        let key = "";
        while i < n and substr(head, i, 1) != " " and substr(head, i, 1) != "\t" and substr(head, i, 1) != "=" {
            key = key + substr(head, i, 1);
            i = i + 1;
        }
        let j = i;
        while j < n and (substr(head, j, 1) == " " or substr(head, j, 1) == "\t") {
            j = j + 1;
        }
        if j < n and substr(head, j, 1) == "=" {
            j = j + 1;
            while j < n and (substr(head, j, 1) == " " or substr(head, j, 1) == "\t") {
                j = j + 1;
            }
            let q = substr(head, j, 1);
            if q == "\"" or q == "'" {
                // 逐字符找配对引号（中文安全）
                let end = std.xml._find_c(head, j + 1, q);
                if end >= 0 {
                    attrs[key] = std.xml.unescape(substr(head, j + 1, end - j - 1));
                    i = end + 1;
                    continue;
                }
                // 引号未闭合：取到末尾
                attrs[key] = std.xml.unescape(substr(head, j + 1, n - j - 1));
                i = n;
            } else {
                // 无引号值
                let v = "";
                while j < n and substr(head, j, 1) != " " and substr(head, j, 1) != "\t" {
                    v = v + substr(head, j, 1);
                    j = j + 1;
                }
                attrs[key] = std.xml.unescape(v);
                i = j;
            }
        } else {
            // 布尔型单独属性
            if key != "" {
                attrs[key] = "";
            }
            i = i + 1;
        }
    }
    [name, attrs]
}

// 内部：递归解析，pos 指向 < 之后。返回 [节点, 新pos, 子树累积文本]
fn _parse_node(s, pos) {
    // 读标签头到 >
    let gt = std.xml._find_c(s, pos, ">");
    if gt < 0 {
        return [{"tag": "", "attrs": {}, "children": [], "text": ""}, len(s), ""];
    }
    let head = substr(s, pos, gt - pos);
    let selfclose = 0;
    if substr(head, len(head) - 1, 1) == "/" {
        selfclose = 1;
        head = substr(head, 0, len(head) - 1);
    }
    let ha = std.xml._parse_head(head);
    let node = {"tag": ha[0], "attrs": ha[1], "children": [], "text": ""};
    pos = gt + 1;
    if selfclose == 1 {
        return [node, pos, ""];
    }
    let close = "</" + ha[0] + ">";
    let txt = "";
    while pos < len(s) {
        // 文本段：逐字符扫到下一个 <
        let lt = std.xml._find_c(s, pos, "<");
        if lt < 0 {
            break;
        }
        if lt > pos {
            txt = txt + substr(s, pos, lt - pos);
        }
        pos = lt;
        // CDATA
        if std.xml._find_sub(s, pos, "<![CDATA[") == pos {
            let cend = std.xml._find_sub(s, pos + 9, "]]>");
            if cend >= 0 {
                txt = txt + substr(s, pos + 9, cend - pos - 9);
                pos = cend + 3;
                continue;
            }
            break;
        }
        // 注释 <!-- -->
        if std.xml._find_sub(s, pos, "<!--") == pos {
            let cend = std.xml._find_sub(s, pos + 4, "-->");
            if cend >= 0 {
                pos = cend + 3;
                continue;
            }
            break;
        }
        // 声明/处理指令 <? ... ?> 或 <! ... >
        if std.xml._find_sub(s, pos, "<?") == pos or std.xml._find_sub(s, pos, "<!") == pos {
            let cend = std.xml._find_c(s, pos, ">");
            if cend >= 0 {
                pos = cend + 1;
                continue;
            }
            break;
        }
        // 闭合标签
        if std.xml._find_sub(s, pos, "</") == pos {
            let gt2 = std.xml._find_c(s, pos, ">");
            if gt2 >= 0 {
                pos = gt2 + 1;
            } else {
                pos = len(s);
            }
            node["text"] = std.xml._trim(txt);
            return [node, pos, txt];
        }
        // 子节点
        let r = std.xml._parse_node(s, pos + 1);
        node["children"] = node["children"] + [r[0]];
        pos = r[1];
        txt = txt + r[2];
    }
    node["text"] = std.xml._trim(txt);
    [node, pos, txt]
}

// 解析 XML 文本 -> 根节点（跳过前导 <?...?> / <!...>）
fn parse(text) {
    let start = 0;
    let n = len(text);
    while start < n and substr(text, start, 1) != "<" {
        start = start + 1;
    }
    while start >= 0 and start < n and (substr(text, start + 1, 1) == "?" or substr(text, start + 1, 1) == "!") {
        let gt = std.xml._find_c(text, start, ">");
        if gt < 0 {
            start = -1;
            break;
        }
        start = gt + 1;
        while start < n and substr(text, start, 1) != "<" {
            start = start + 1;
        }
        if start >= n {
            start = -1;
            break;
        }
    }
    if start < 0 {
        start = 0;
    }
    let r = std.xml._parse_node(text, start + 1);
    r[0]
}

// 内部：递归收集指定 tag 的子孙节点
fn _find_all(node, tag, acc) {
    let ch = node["children"];
    let i = 0;
    while i < len(ch) {
        if ch[i]["tag"] == tag {
            acc = acc + [ch[i]];
        }
        acc = std.xml._find_all(ch[i], tag, acc);
        i = i + 1;
    }
    acc
}

// 所有指定 tag 的子孙节点
fn find_all(node, tag) {
    std.xml._find_all(node, tag, [])
}

// 第一个指定 tag 的子孙节点（找不到返回 ""）
fn find(node, tag) {
    let all = std.xml.find_all(node, tag);
    if len(all) > 0 {
        return all[0];
    }
    ""
}

// 属性值（无则返回 ""）
fn attr(node, name) {
    let a = node["attrs"];
    let ks = keys(a);
    let i = 0;
    while i < len(ks) {
        if ks[i] == name {
            return a[name];
        }
        i = i + 1;
    }
    ""
}

// 节点及其子孙的累积文本
fn text(node) {
    let out = node["text"];
    let ch = node["children"];
    let i = 0;
    while i < len(ch) {
        let t = std.xml.text(ch[i]);
        if t != "" {
            if out != "" {
                out = out + " ";
            }
            out = out + t;
        }
        i = i + 1;
    }
    out
}

// 读文件并解析
fn load_file(file) {
    std.xml.parse(read_file(file))
}
