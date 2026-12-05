//! 把字符流切成行，并让单行占用的内存有界。
//!
//! 缓冲只保留到上限加一小段前瞻，多出的字符直接丢弃：下游按字节截断时，
//! 截断点一定落在这段缓冲里。截断标记只有 Log::truncate_line 一个所有者。

pub struct LineAssembler {
    line: String,
    capacity: usize,
    skip_next_lf: bool,
    /// 已收下的字符数：上限按字符计，逐字符数一遍整行会让超长行退化成 O(n·容量)。
    len: usize,
}

impl LineAssembler {
    /// max_bytes 与 Log::MAX_LINE_BYTES 一致；lookahead_chars 是上限之外额外保留的长度。
    pub fn new(max_bytes: usize, lookahead_chars: usize) -> Self {
        LineAssembler {
            line: String::new(),
            capacity: max_bytes + lookahead_chars,
            skip_next_lf: false,
            len: 0,
        }
    }

    /// 喂入一块文本，返回其中已成形的行（可能 0 到多条）。
    pub fn feed(&mut self, chunk: &str) -> Vec<String> {
        let mut lines = Vec::new();

        for c in chunk.chars() {
            match c {
                '\r' => {
                    // CR 单独也是行结束；紧随其后的 LF 不再另起一行
                    lines.push(self.take_line());
                    self.skip_next_lf = true;
                }
                '\n' => {
                    if self.skip_next_lf {
                        self.skip_next_lf = false;
                    } else {
                        lines.push(self.take_line());
                    }
                }
                _ => {
                    self.skip_next_lf = false;
                    if self.len < self.capacity {
                        self.line.push(c);
                        self.len += 1;
                    }
                }
            }
        }

        lines
    }

    /// 流结束时取出残留内容；没有残留返回 None。
    pub fn flush(&mut self) -> Option<String> {
        if self.line.is_empty() {
            None
        } else {
            Some(self.take_line())
        }
    }

    fn take_line(&mut self) -> String {
        self.len = 0;
        std::mem::take(&mut self.line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(assembler: &mut LineAssembler, text: &str) -> Vec<String> {
        assembler.feed(text)
    }

    #[test]
    fn splits_lf() {
        let mut a = LineAssembler::new(8192, 4096);
        assert_eq!(feed(&mut a, "one\ntwo\n"), vec!["one", "two"]);
    }

    #[test]
    fn splits_crlf() {
        let mut a = LineAssembler::new(8192, 4096);
        assert_eq!(feed(&mut a, "one\r\ntwo\r\n"), vec!["one", "two"]);
    }

    #[test]
    fn splits_lone_cr() {
        let mut a = LineAssembler::new(8192, 4096);
        assert_eq!(feed(&mut a, "one\rtwo\r"), vec!["one", "two"]);
    }

    #[test]
    fn keeps_a_trailing_partial_line_for_flush() {
        let mut a = LineAssembler::new(8192, 4096);
        assert!(feed(&mut a, "tail").is_empty());
        assert_eq!(a.flush(), Some("tail".to_string()));
        assert_eq!(a.flush(), None);
    }

    #[test]
    fn cr_at_chunk_boundary_does_not_double_emit() {
        let mut a = LineAssembler::new(8192, 4096);
        assert_eq!(feed(&mut a, "one\r"), vec!["one"]);
        // 下一块以 LF 开头，它是上一个 CR 的搭档，不能另起一行
        assert_eq!(feed(&mut a, "\ntwo\r\n"), vec!["two"]);
    }

    #[test]
    fn huge_line_is_capped() {
        let mut a = LineAssembler::new(16, 4);
        let text = "x".repeat(100);
        let lines = feed(&mut a, &text);
        assert!(lines.is_empty());
        assert_eq!(a.flush().unwrap().chars().count(), 20);
    }

    #[test]
    fn empty_line_is_kept() {
        let mut a = LineAssembler::new(8192, 4096);
        assert_eq!(feed(&mut a, "\n"), vec![""]);
    }
}
