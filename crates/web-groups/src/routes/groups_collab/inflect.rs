//! `String#singularize` with ActiveSupport's English inflections plus Canvas'
//! `config/initializers/inflections.rb`.

pub use canvas_web_core::routes::groups_collab::inflect::*;


#[cfg(test)]
mod tests {
    use super::singularize;

    #[test]
    fn preserves_unicode_prefixes() {
        assert_eq!(singularize("Équipes"), "Équipe");
        assert_eq!(singularize("東京 Groups"), "東京 Group");
        assert_eq!(singularize("東京"), "東京");
        assert_eq!(singularize("Équipes series"), "Équipes series");
    }

    #[test]
    fn matches_rails() {
        // (input, Rails `singularize`), from `bin/rails runner` on activesupport 8.0.5
        for (a, b) in include!("inflect_vectors.in") {
            assert_eq!(singularize(a), b, "{a}");
        }
    }
}
