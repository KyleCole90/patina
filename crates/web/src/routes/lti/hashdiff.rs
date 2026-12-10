//! Exact port of Ruby's `hashdiff` 1.2.1 (`Hashdiff.diff` and
//! `Hashdiff.best_diff`) for `Lti::OverlayVersion` and
//! `Lti::RegistrationHistoryEntry`.

use serde_json::{Map, Value, json};

#[derive(Clone, Debug)]
pub struct Opts {
    pub similarity: f64,
    pub array_path: bool,
    pub use_lcs: bool,
    pub preserve_key_order: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            similarity: 0.8,
            array_path: false,
            use_lcs: true,
            preserve_key_order: false,
        }
    }
}

#[derive(Clone, Debug)]
enum Prefix {
    Str(String),
    Arr(Vec<Value>),
}

impl Prefix {
    fn root(array_path: bool) -> Self {
        if array_path {
            Prefix::Arr(Vec::new())
        } else {
            Prefix::Str(String::new())
        }
    }

    fn append_key(&self, key: &str) -> Self {
        match self {
            Prefix::Arr(a) => {
                let mut n = a.clone();
                n.push(Value::String(key.to_string()));
                Prefix::Arr(n)
            }
            Prefix::Str(s) => {
                if s.is_empty() {
                    Prefix::Str(key.to_string())
                } else {
                    Prefix::Str(format!("{s}.{key}"))
                }
            }
        }
    }

    fn append_index(&self, idx: usize) -> Self {
        match self {
            Prefix::Arr(a) => {
                let mut n = a.clone();
                n.push(json!(idx));
                Prefix::Arr(n)
            }
            Prefix::Str(s) => Prefix::Str(format!("{s}[{idx}]")),
        }
    }

    fn to_value(&self) -> Value {
        match self {
            Prefix::Str(s) => Value::String(s.clone()),
            Prefix::Arr(a) => Value::Array(a.clone()),
        }
    }
}

/// `Hashdiff.diff(obj1, obj2, opts)`.
pub fn diff(obj1: &Value, obj2: &Value, opts: &Opts) -> Vec<Value> {
    diff_at(obj1, obj2, &Prefix::root(opts.array_path), opts)
}

/// `Hashdiff.best_diff(obj1, obj2, opts)`.
pub fn best_diff(obj1: &Value, obj2: &Value, opts: &Opts) -> Vec<Value> {
    let mut o1 = opts.clone();
    o1.similarity = 0.3;
    let d1 = diff(obj1, obj2, &o1);
    let c1 = count_diff(&d1);

    let mut o2 = opts.clone();
    o2.similarity = 0.5;
    let d2 = diff(obj1, obj2, &o2);
    let c2 = count_diff(&d2);

    let mut o3 = opts.clone();
    o3.similarity = 0.8;
    let d3 = diff(obj1, obj2, &o3);
    let c3 = count_diff(&d3);

    let (c, d) = if c1 < c2 { (c1, d1) } else { (c2, d2) };
    if c < c3 { d } else { d3 }
}

fn diff_at(obj1: &Value, obj2: &Value, prefix: &Prefix, opts: &Opts) -> Vec<Value> {
    if obj1.is_null() && obj2.is_null() {
        return Vec::new();
    }
    if obj1.is_null() || obj2.is_null() || !comparable(obj1, obj2) {
        return vec![json!(["~", prefix.to_value(), obj1, obj2])];
    }
    match (obj1, obj2) {
        (Value::Array(a), Value::Array(b)) => {
            if opts.use_lcs {
                lcs_compare_arrays(a, b, prefix, opts)
            } else {
                linear_compare_arrays(a, b, prefix, opts)
            }
        }
        (Value::Object(a), Value::Object(b)) => compare_hashes(a, b, prefix, opts),
        _ => {
            if values_equal(obj1, obj2) {
                Vec::new()
            } else {
                vec![json!(["~", prefix.to_value(), obj1, obj2])]
            }
        }
    }
}

fn comparable(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(_), Value::Array(_))
        | (Value::Object(_), Value::Object(_))
        | (Value::String(_), Value::String(_)) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => {
            let x_int = x.is_i64() || x.is_u64();
            let y_int = y.is_i64() || y.is_u64();
            x_int == y_int
        }
        _ => false,
    }
}

fn values_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            if let (Some(xi), Some(yi)) = (x.as_i64(), y.as_i64()) {
                xi == yi
            } else if let (Some(xu), Some(yu)) = (x.as_u64(), y.as_u64()) {
                xu == yu
            } else {
                x.as_f64() == y.as_f64()
            }
        }
        _ => a == b,
    }
}

fn compare_hashes(a: &Map<String, Value>, b: &Map<String, Value>, prefix: &Prefix, opts: &Opts) -> Vec<Value> {
    if a.is_empty() && b.is_empty() {
        return Vec::new();
    }
    let mut result = Vec::new();
    if opts.preserve_key_order {
        for (k, v1) in a {
            let p = prefix.append_key(k);
            if let Some(v2) = b.get(k) {
                result.extend(diff_at(v1, v2, &p, opts));
            } else {
                result.push(json!(["-", p.to_value(), v1]));
            }
        }
        for (k, v2) in b {
            if !a.contains_key(k) {
                let p = prefix.append_key(k);
                result.push(json!(["+", p.to_value(), v2]));
            }
        }
    } else {
        let mut deleted: Vec<&String> = a.keys().filter(|k| !b.contains_key(*k)).collect();
        let mut common: Vec<&String> = a.keys().filter(|k| b.contains_key(*k)).collect();
        let mut added: Vec<&String> = b.keys().filter(|k| !a.contains_key(*k)).collect();
        deleted.sort();
        common.sort();
        added.sort();
        for k in deleted {
            let p = prefix.append_key(k);
            result.push(json!(["-", p.to_value(), &a[k]]));
        }
        for k in common {
            let p = prefix.append_key(k);
            result.extend(diff_at(&a[k], &b[k], &p, opts));
        }
        for k in added {
            let p = prefix.append_key(k);
            result.push(json!(["+", p.to_value(), &b[k]]));
        }
    }
    result
}

fn count_nodes(obj: &Value) -> usize {
    match obj {
        // Ruby: `return 0 unless obj` (nil and false are falsy)
        Value::Null | Value::Bool(false) => 0,
        Value::Array(a) => a.iter().map(count_nodes).sum(),
        Value::Object(m) => m.values().map(count_nodes).sum(),
        _ => 1,
    }
}

fn count_diff(diffs: &[Value]) -> usize {
    diffs
        .iter()
        .map(|item| {
            let old_c = item.get(2).map_or(0, count_nodes);
            let new_c = item.get(3).map_or(0, count_nodes);
            old_c + new_c
        })
        .sum()
}

fn similar(a: &Value, b: &Value, opts: &Opts) -> bool {
    if !matches!(a, Value::Array(_) | Value::Object(_)) && !matches!(b, Value::Array(_) | Value::Object(_)) {
        return comparable(a, b) && values_equal(a, b);
    }
    let count_a = count_nodes(a);
    let count_b = count_nodes(b);
    if count_a + count_b == 0 {
        return true;
    }
    let diffs = count_diff(&diff(a, b, opts));
    (1.0 - (diffs as f64) / ((count_a + count_b) as f64)) >= opts.similarity
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dir {
    TopLeft,
    Top,
    Left,
    Both,
}

fn lcs(a: &[Value], b: &[Value], opts: &Opts) -> Vec<(usize, usize)> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut table = vec![vec![(Dir::Top, 0usize); a.len()]; b.len()];
    for bi in 0..b.len() {
        for ai in 0..a.len() {
            if similar(&a[ai], &b[bi], opts) {
                let tl = if ai > 0 && bi > 0 { table[bi - 1][ai - 1].1 } else { 0 };
                table[bi][ai] = (Dir::TopLeft, tl + 1);
            } else {
                let top = if bi > 0 { table[bi - 1][ai].1 } else { 0 };
                let left = if ai > 0 { table[bi][ai - 1].1 } else { 0 };
                let count = top.max(left);
                let dir = if top > left {
                    Dir::Top
                } else if top < left {
                    Dir::Left
                } else if bi == 0 {
                    Dir::Top
                } else if ai == 0 {
                    Dir::Left
                } else {
                    Dir::Both
                };
                table[bi][ai] = (dir, count);
            }
        }
    }
    let mut vector = Vec::new();
    let mut x = a.len() as isize - 1;
    let mut y = b.len() as isize - 1;
    while x >= 0 && y >= 0 && table[y as usize][x as usize].1 > 0 {
        match table[y as usize][x as usize].0 {
            Dir::Both | Dir::Left => x -= 1,
            Dir::Top => y -= 1,
            Dir::TopLeft => {
                vector.insert(0, (x as usize, y as usize));
                x -= 1;
                y -= 1;
            }
        }
    }
    vector
}

fn lcs_compare_arrays(a: &[Value], b: &[Value], prefix: &Prefix, opts: &Opts) -> Vec<Value> {
    if a.is_empty() && b.is_empty() {
        return Vec::new();
    }
    if a.is_empty() {
        return b
            .iter()
            .enumerate()
            .map(|(i, v)| json!(["+", prefix.append_index(i).to_value(), v]))
            .collect();
    }
    if b.is_empty() {
        return (0..a.len())
            .rev()
            .map(|i| json!(["-", prefix.append_index(i).to_value(), &a[i]]))
            .collect();
    }
    let mut result = Vec::new();
    let mut links = lcs(a, b, opts);
    for &(ai, bi) in &links {
        let p = prefix.append_index(ai);
        result.extend(diff_at(&a[ai], &b[bi], &p, opts));
    }
    links.push((a.len(), b.len()));
    let mut last_x: isize = -1;
    let mut last_y: isize = -1;
    for (x, y) in links {
        let xi = x as isize;
        let yi = y as isize;
        if xi > last_x + 1 {
            for i in (0..=(xi - last_x - 2)).rev() {
                let idx = (last_y + i + 1) as usize;
                let a_idx = (i + last_x + 1) as usize;
                result.push(json!(["-", prefix.append_index(idx).to_value(), &a[a_idx]]));
            }
        }
        if yi > last_y + 1 {
            for i in 0..=(yi - last_y - 2) {
                let idx = (last_y + i + 1) as usize;
                result.push(json!(["+", prefix.append_index(idx).to_value(), &b[idx]]));
            }
        }
        last_x = xi;
        last_y = yi;
    }
    result
}

fn linear_compare_arrays(old_array: &[Value], new_array: &[Value], prefix: &Prefix, opts: &Opts) -> Vec<Value> {
    if old_array.is_empty() && new_array.is_empty() {
        return Vec::new();
    }
    let mut old_index: usize = 0;
    let mut new_index: usize = 0;
    let mut expected_additions: isize = new_array.len() as isize - old_array.len() as isize;
    let mut additions = Vec::new();
    let mut deletions = Vec::new();
    let mut differences = Vec::new();

    loop {
        if old_index < old_array.len() && new_index >= new_array.len() {
            deletions.push(json!(["-", prefix.append_index(old_index).to_value(), &old_array[old_index]]));
        } else if new_index < new_array.len() && old_index >= old_array.len() {
            additions.push(json!(["+", prefix.append_index(new_index).to_value(), &new_array[new_index]]));
        } else {
            let p = prefix.append_index(old_index);
            let difference = diff_at(&old_array[old_index], &new_array[new_index], &p, opts);
            if !difference.is_empty() {
                let mut match_add = None;
                if expected_additions > 0 {
                    for i in 1..=(expected_additions as usize) {
                        if new_index + i < new_array.len()
                            && diff_at(&old_array[old_index], &new_array[new_index + i], &p, opts).is_empty()
                        {
                            match_add = Some(new_index + i);
                            break;
                        }
                    }
                }
                if let Some(m) = match_add {
                    for i in new_index..m {
                        additions.push(json!(["+", prefix.append_index(i).to_value(), &new_array[i]]));
                    }
                    expected_additions -= (m - new_index) as isize;
                    new_index = m;
                }
                let mut match_del = None;
                if expected_additions < 0 {
                    for i in 1..=(expected_additions.unsigned_abs()) {
                        if old_index + i < old_array.len()
                            && diff_at(&old_array[old_index + i], &new_array[new_index], &p, opts).is_empty()
                        {
                            match_del = Some(old_index + i);
                            break;
                        }
                    }
                }
                if let Some(m) = match_del {
                    for i in old_index..m {
                        deletions.push(json!(["-", prefix.append_index(i).to_value(), &old_array[i]]));
                    }
                    expected_additions += (m as isize) - (new_index as isize);
                    old_index = m;
                }
                if match_add.is_none() && match_del.is_none() {
                    differences.extend(difference);
                }
            }
        }
        old_index += 1;
        new_index += 1;
        if old_index >= old_array.len() && new_index >= new_array.len() {
            break;
        }
    }
    deletions.reverse();
    differences.extend(additions);
    differences.extend(deletions);
    differences
}
