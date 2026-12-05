//! 增量 UTF-8 解码：子进程输出按块读入，多字节字符可能被切在块边界上。
//!
//! 不能直接对每块用 from_utf8_lossy，否则块边界上的半个字符会变成 U+FFFD。

pub struct Utf8Decoder {
    pending: Vec<u8>,
}

impl Default for Utf8Decoder {
    fn default() -> Self {
        Utf8Decoder::new()
    }
}

impl Utf8Decoder {
    pub fn new() -> Self {
        Utf8Decoder {
            pending: Vec::new(),
        }
    }

    /// 追加一块字节，返回其中已经能解码的文本；不完整的尾部留到下次。
    pub fn push(&mut self, chunk: &[u8]) -> String {
        self.pending.extend_from_slice(chunk);
        let mut out = String::new();

        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(text) => {
                    out.push_str(text);
                    self.pending.clear();
                    break;
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    // valid 之前一定是合法 UTF-8，unwrap 不会失败
                    out.push_str(std::str::from_utf8(&self.pending[..valid]).unwrap());

                    match error.error_len() {
                        // 真正非法的字节：替换掉，继续往后解
                        Some(length) => {
                            out.push('\u{fffd}');
                            self.pending.drain(..valid + length);
                        }
                        // 尾部不完整：留到下一块再拼
                        None => {
                            self.pending.drain(..valid);
                            break;
                        }
                    }
                }
            }
        }

        out
    }

    /// 流结束时调用：残留的半截序列按一个替换字符交出去。
    ///
    /// .NET 的 StreamReader 在流末尾遇到被切断的多字节字符时也是这么处理的，
    /// 直接把 pending 丢掉会让最后半个字符无声消失。
    pub fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }

        self.pending.clear();
        "\u{fffd}".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_utf8_across_chunks() {
        let mut decoder = Utf8Decoder::new();
        let bytes = "作".as_bytes(); // 3 字节

        assert_eq!(decoder.push(&bytes[..1]), "");
        assert_eq!(decoder.push(&bytes[1..]), "作");
    }

    #[test]
    fn replaces_invalid_bytes() {
        let mut decoder = Utf8Decoder::new();
        assert_eq!(decoder.push(&[b'a', 0xff, b'b']), "a\u{fffd}b");
    }

    #[test]
    fn keeps_plain_ascii() {
        let mut decoder = Utf8Decoder::new();
        assert_eq!(decoder.push(b"hello"), "hello");
        assert_eq!(decoder.push(b" world"), " world");
    }

    #[test]
    fn incomplete_tail_becomes_one_replacement_character_at_eof() {
        let mut decoder = Utf8Decoder::new();
        assert_eq!(decoder.push(&"作".as_bytes()[..2]), "");
        assert_eq!(decoder.finish(), "\u{fffd}");
        assert_eq!(decoder.finish(), "");
    }
}
