//! Local ids of the rows policy reads, one type per table.

macro_rules! ids {
    ($($name:ident),*) => {$(
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub i64);
    )*};
}

ids!(AccountId, CourseId, UserId, RoleId);
