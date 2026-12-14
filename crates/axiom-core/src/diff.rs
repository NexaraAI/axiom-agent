#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffLine {
    Context(String),
    Add(String),
    Remove(String),
}

pub fn line_diff(old: &str, new: &str) -> Vec<DiffLine> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    if a.len() * b.len() > 4_000_000 {
        let mut out = Vec::new();
        for l in &a {
            out.push(DiffLine::Remove((*l).to_string()));
        }
        for l in &b {
            out.push(DiffLine::Add((*l).to_string()));
        }
        return out;
    }
    let rows = a.len() + 1;
    let cols = b.len() + 1;
    let mut dp = vec![vec![0usize; cols]; rows];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            out.push(DiffLine::Context(a[i].to_string()));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push(DiffLine::Remove(a[i].to_string()));
            i += 1;
        } else {
            out.push(DiffLine::Add(b[j].to_string()));
            j += 1;
        }
    }
    while i < a.len() {
        out.push(DiffLine::Remove(a[i].to_string()));
        i += 1;
    }
    while j < b.len() {
        out.push(DiffLine::Add(b[j].to_string()));
        j += 1;
    }
    out
}

pub fn unified(old: &str, new: &str, label: &str) -> String {
    let mut s = String::new();
    s.push_str(&format!("--- a/{}\n+++ b/{}\n", label, label));
    for line in line_diff(old, new) {
        match line {
            DiffLine::Context(t) => {
                s.push(' ');
                s.push_str(&t);
            }
            DiffLine::Add(t) => {
                s.push('+');
                s.push_str(&t);
            }
            DiffLine::Remove(t) => {
                s.push('-');
                s.push_str(&t);
            }
        }
        s.push('\n');
    }
    s
}

pub fn changed_lines(old: &str, new: &str) -> (usize, usize) {
    let mut add = 0;
    let mut del = 0;
    for l in line_diff(old, new) {
        match l {
            DiffLine::Add(_) => add += 1,
            DiffLine::Remove(_) => del += 1,
            DiffLine::Context(_) => {}
        }
    }
    (add, del)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_add_remove() {
        let (a, d) = changed_lines("one\ntwo\n", "one\nthree\n");
        assert_eq!((a, d), (1, 1));
    }

    #[test]
    fn identical_has_no_changes() {
        let (a, d) = changed_lines("x\n", "x\n");
        assert_eq!((a, d), (0, 0));
    }

    #[test]
    fn unified_prefixes() {
        let u = unified("a\n", "b\n", "f.txt");
        assert!(u.starts_with("--- a/f.txt\n+++ b/f.txt\n"));
        assert!(u.contains("-a"));
        assert!(u.contains("+b"));
    }
}
