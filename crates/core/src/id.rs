//! Switchman ids (switchman 4.2.4 `lib/switchman/shard.rb`). A global id is
//! `shard_id * 10^13 + local_id`; ids under 10^13 carry no shard and belong to
//! the current one, which in this install is the default shard.

pub const IDS_PER_SHARD: i64 = 10_000_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GlobalId(pub i64);

impl GlobalId {
    /// 0 for an id with no shard part.
    pub fn shard(self) -> i64 {
        self.0 / IDS_PER_SHARD
    }

    pub fn local(self) -> i64 {
        self.0 % IDS_PER_SHARD
    }

    /// Switchman `Shard.short_id_for`: `"S~L"` for foreign IDs, `"L"` for local.
    pub fn to_param(self) -> String {
        let shard = self.shard();
        if shard == 0 {
            self.0.to_string()
        } else {
            format!("{shard}~{}", self.local())
        }
    }

    /// `"123"` or the short form `"S~L"` (`lib/api.rb` `ID`), as `api_find` takes them.
    pub fn parse(s: &str) -> Option<GlobalId> {
        let num = |p: &str| {
            (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                .then(|| p.parse::<i64>().ok())
                .flatten()
        };
        match s.split_once('~') {
            None => num(s).map(GlobalId),
            Some((shard, local)) => {
                let (shard, local) = (num(shard)?, num(local)?);
                (local < IDS_PER_SHARD)
                    .then(|| shard.checked_mul(IDS_PER_SHARD)?.checked_add(local))
                    .flatten()
                    .map(GlobalId)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_parses() {
        let id = GlobalId(2 * IDS_PER_SHARD + 17);
        assert_eq!((id.shard(), id.local()), (2, 17));
        assert_eq!(GlobalId(17).shard(), 0);
        assert_eq!(GlobalId::parse("2~17"), Some(id));
        assert_eq!(GlobalId::parse("20000000000017"), Some(id));
        for bad in ["", "~1", "1~", "a", "-1", "1~10000000000000", "1.5"] {
            assert_eq!(GlobalId::parse(bad), None, "{bad}");
        }
    }
}
