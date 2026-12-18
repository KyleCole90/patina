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

    /// The value of a key column with no Switchman reflection (Rails renders
    /// it as stored): local when it is on `owner`'s non-default shard.
    pub fn stored_on(self, owner: i64) -> i64 {
        let shard = GlobalId(owner).shard();
        if shard != 0 && self.shard() == shard { self.local() } else { self.0 }
    }

    /// Inverse of `stored_on`: an id read from data on `self`'s shard, made
    /// global when it is shard-local there.
    pub fn with_local(self, id: i64) -> i64 {
        let shard = self.shard();
        if shard != 0 && id > 0 && id < IDS_PER_SHARD { shard * IDS_PER_SHARD + id } else { id }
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
    fn stored_on_localizes_only_the_owners_shard() {
        let owner = 2 * IDS_PER_SHARD + 5;
        assert_eq!(GlobalId(2 * IDS_PER_SHARD + 1).stored_on(owner), 1);
        assert_eq!(GlobalId(3 * IDS_PER_SHARD + 1).stored_on(owner), 3 * IDS_PER_SHARD + 1);
        assert_eq!(GlobalId(7).stored_on(owner), 7);
        assert_eq!(GlobalId(2 * IDS_PER_SHARD + 1).stored_on(5), 2 * IDS_PER_SHARD + 1);
    }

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
