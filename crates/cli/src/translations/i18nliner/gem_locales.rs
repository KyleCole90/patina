//! Manual English translations loaded by `i18n_environment` / `I18nliner.manual_translations`.
use crate::Result;
use crate::translations::yaml_ops::{deep_merge, hash_set};
use canvas_core::yaml::{self, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

const WILL_PAGINATE_EN: &str = r####"en:
  will_paginate:
    previous_label: "&#8592; Previous"
    previous_aria_label: "Previous page"
    next_label: "Next &#8594;"
    next_aria_label: "Next page"
    page_gap: "&hellip;"
    container_aria_label: "Pagination"
    page_aria_label: "Page %{page}"

    page_entries_info:
      single_page:
        zero:  "No %{model} found"
        one:   "Displaying 1 %{model}"
        other: "Displaying all %{count} %{model}"
      single_page_html:
        zero:  "No %{model} found"
        one:   "Displaying <b>1</b> %{model}"
        other: "Displaying <b>all&nbsp;%{count}</b> %{model}"

      multi_page: "Displaying %{model} %{from} - %{to} of %{count} in total"
      multi_page_html: "Displaying %{model} <b>%{from}&nbsp;-&nbsp;%{to}</b> of <b>%{count}</b> in total"

    # models:
    #   entry:
    #     zero:  entries
    #     one:   entry
    #     few:   entries
    #     other: entries

    # line_item:
    #   page_entries_info:
    #     single_page:
    #       zero:  "Your shopping cart is empty"
    #       one:   "Displaying one item in your cart"
    #       other: "Displaying all %{count} items"
    #     multi_page: "Displaying items %{from} - %{to} of %{count} in total"
"####;

const ACTIVESUPPORT_EN: &str = r####"en:
  date:
    formats:
      # Use the strftime parameters for formats.
      # When no format has been given, it uses default.
      # You can provide other formats here if you like!
      default: "%Y-%m-%d"
      short: "%b %d"
      long: "%B %d, %Y"

    day_names: [Sunday, Monday, Tuesday, Wednesday, Thursday, Friday, Saturday]
    abbr_day_names: [Sun, Mon, Tue, Wed, Thu, Fri, Sat]

    # Don't forget the nil at the beginning; there's no such thing as a 0th month
    month_names: [~, January, February, March, April, May, June, July, August, September, October, November, December]
    abbr_month_names: [~, Jan, Feb, Mar, Apr, May, Jun, Jul, Aug, Sep, Oct, Nov, Dec]
    # Used in date_select and datetime_select.
    order:
      - year
      - month
      - day

  time:
    formats:
      default: "%a, %d %b %Y %H:%M:%S %z"
      short: "%d %b %H:%M"
      long: "%B %d, %Y %H:%M"
    am: "am"
    pm: "pm"

# Used in array.to_sentence.
  support:
    array:
      words_connector: ", "
      two_words_connector: " and "
      last_word_connector: ", and "
  number:
    # Used in NumberHelper.number_to_delimited()
    # These are also the defaults for 'currency', 'percentage', 'precision', and 'human'
    format:
      # Sets the separator between the units, for more precision (e.g. 1.0 / 2.0 == 0.5)
      separator: "."
      # Delimits thousands (e.g. 1,000,000 is a million) (always in groups of three)
      delimiter: ","
      # Number of decimals, behind the separator (the number 1 with a precision of 2 gives: 1.00)
      precision: 3
      # Determine how rounding is performed (see BigDecimal::mode)
      round_mode: default
      # If set to true, precision will mean the number of significant digits instead
      # of the number of decimal digits (1234 with precision 2 becomes 1200, 1.23543 becomes 1.2)
      significant: false
      # If set, the zeros after the decimal separator will always be stripped (e.g.: 1.200 will be 1.2)
      strip_insignificant_zeros: false

    # Used in NumberHelper.number_to_currency()
    currency:
      format:
        # Where is the currency sign? %u is the currency unit, %n is the number (default: $5.00)
        format: "%u%n"
        negative_format: "-%u%n"
        unit: "$"
        # These six are to override number.format and are optional
        separator: "."
        delimiter: ","
        precision: 2
        # round_mode:
        significant: false
        strip_insignificant_zeros: false

    # Used in NumberHelper.number_to_percentage()
    percentage:
      format:
        # These five are to override number.format and are optional
        # separator:
        delimiter: ""
        # precision:
        # significant: false
        # strip_insignificant_zeros: false
        format: "%n%"

    # Used in NumberHelper.number_to_rounded()
    precision:
      format:
        # These five are to override number.format and are optional
        # separator:
        delimiter: ""
        # precision:
        # significant: false
        # strip_insignificant_zeros: false

    # Used in NumberHelper.number_to_human_size() and NumberHelper.number_to_human()
    human:
      format:
        # These six are to override number.format and are optional
        # separator:
        delimiter: ""
        precision: 3
        # round_mode:
        significant: true
        strip_insignificant_zeros: true
      # Used in number_to_human_size()
      storage_units:
        # Storage units output formatting.
        # %u is the storage unit, %n is the number (default: 2 MB)
        format: "%n %u"
        units:
          byte:
            one:   "Byte"
            other: "Bytes"
          kb: "KB"
          mb: "MB"
          gb: "GB"
          tb: "TB"
          pb: "PB"
          eb: "EB"
          zb: "ZB"
      # Used in NumberHelper.number_to_human()
      decimal_units:
        format: "%n %u"
        # Decimal units output formatting
        # By default we will only quantify some of the exponents
        # but the commented ones might be defined or overridden
        # by the user.
        units:
          # femto: Quadrillionth
          # pico: Trillionth
          # nano: Billionth
          # micro: Millionth
          # mili: Thousandth
          # centi: Hundredth
          # deci: Tenth
          unit: ""
          # ten:
          #   one: Ten
          #   other: Tens
          # hundred: Hundred
          thousand: Thousand
          million: Million
          billion: Billion
          trillion: Trillion
          quadrillion: Quadrillion
"####;

const ACTIVEMODEL_EN: &str = r####"en:
  errors:
    # The default format to use in full error messages.
    format: "%{attribute} %{message}"

    # The values :model, :attribute and :value are always available for interpolation
    # The value :count is available when applicable. Can be used for pluralization.
    messages:
      model_invalid: "Validation failed: %{errors}"
      inclusion: "is not included in the list"
      exclusion: "is reserved"
      invalid: "is invalid"
      confirmation: "doesn't match %{attribute}"
      accepted: "must be accepted"
      empty: "can't be empty"
      blank: "can't be blank"
      present: "must be blank"
      too_long:
        one: "is too long (maximum is 1 character)"
        other: "is too long (maximum is %{count} characters)"
      password_too_long: "is too long"
      too_short:
        one: "is too short (minimum is 1 character)"
        other: "is too short (minimum is %{count} characters)"
      wrong_length:
        one: "is the wrong length (should be 1 character)"
        other: "is the wrong length (should be %{count} characters)"
      not_a_number: "is not a number"
      not_an_integer: "must be an integer"
      greater_than: "must be greater than %{count}"
      greater_than_or_equal_to: "must be greater than or equal to %{count}"
      equal_to: "must be equal to %{count}"
      less_than: "must be less than %{count}"
      less_than_or_equal_to: "must be less than or equal to %{count}"
      other_than: "must be other than %{count}"
      in: "must be in %{count}"
      odd: "must be odd"
      even: "must be even"
"####;

const ACTIVERECORD_EN: &str = r####"en:
  # Attributes names common to most models
  #attributes:
    #created_at: "Created at"
    #updated_at: "Updated at"

  # Default error messages
  errors:
    messages:
      required: "must exist"
      taken: "has already been taken"

  # Active Record models configuration
  activerecord:
    errors:
      messages:
        record_invalid: "Validation failed: %{errors}"
        restrict_dependent_destroy:
          has_one: "Cannot delete record because a dependent %{record} exists"
          has_many: "Cannot delete record because dependent %{record} exist"
        # Append your own errors here or at the model/attributes scope.

      # You can define own errors for models or model attributes.
      # The values :model, :attribute and :value are always available for interpolation.
      #
      # For example,
      #   models:
      #     user:
      #       blank: "This is a custom blank message for %{model}: %{attribute}"
      #       attributes:
      #         login:
      #           blank: "This is a custom blank message for User login"
      # Will define custom blank validation message for User model and
      # custom blank validation message for login attribute of User model.
      #models:

    # Translate model names. Used in Model.human_name().
    #models:
      # For example,
      #   user: "Dude"
      # will translate User model name to "Dude"

    # Translate model attribute names. Used in Model.human_attribute_name(attribute).
    #attributes:
      # For example,
      #   user:
      #     login: "Handle"
      # will translate User attribute "login" as "Handle"
"####;

const ACTIONVIEW_EN: &str = r####""en":
  # Used in distance_of_time_in_words(), distance_of_time_in_words_to_now(), time_ago_in_words()
  datetime:
    distance_in_words:
      half_a_minute: "half a minute"
      less_than_x_seconds:
        one:   "less than 1 second"
        other: "less than %{count} seconds"
      x_seconds:
        one:   "1 second"
        other: "%{count} seconds"
      less_than_x_minutes:
        one:   "less than a minute"
        other: "less than %{count} minutes"
      x_minutes:
        one:   "1 minute"
        other: "%{count} minutes"
      about_x_hours:
        one:   "about 1 hour"
        other: "about %{count} hours"
      x_days:
        one:   "1 day"
        other: "%{count} days"
      about_x_months:
        one:   "about 1 month"
        other: "about %{count} months"
      x_months:
        one:   "1 month"
        other: "%{count} months"
      about_x_years:
        one:   "about 1 year"
        other: "about %{count} years"
      over_x_years:
        one:   "over 1 year"
        other: "over %{count} years"
      almost_x_years:
        one:   "almost 1 year"
        other: "almost %{count} years"
    prompts:
      year:   "Year"
      month:  "Month"
      day:    "Day"
      hour:   "Hour"
      minute: "Minute"
      second: "Seconds"

  helpers:
    select:
      # Default value for :prompt => true in FormOptionsHelper
      prompt: "Please select"

    # Default translation keys for submit and button FormHelper
    submit:
      create: 'Create %{model}'
      update: 'Update %{model}'
      submit: 'Save %{model}'
"####;

const GEM_LOCALES: &[&str] = &[
    WILL_PAGINATE_EN,
    ACTIVESUPPORT_EN,
    ACTIVEMODEL_EN,
    ACTIVERECORD_EN,
    ACTIONVIEW_EN,
];

/// Load the exact `I18n.backend.send(:translations)[:en]` hash built by
/// `i18n_environment`, with `number.nth` represented as `{}` (matching
/// `activesupport/lib/active_support/locale/en.rb` after `Proc` removal).
pub fn load_manual_en(base: &Path) -> Result<Value> {
    let mut root = Value::Hash(Vec::new());
    for src in GEM_LOCALES {
        let doc = yaml::decode(src)?;
        deep_merge(&mut root, doc);
    }

    // ActiveSupport's `en.rb` defines `en.number.nth.{ordinals,ordinalized}` as Procs;
    // `I18nTasks::Extract#remove_dynamic_translations` drops the Procs leaving `nth: {}`.
    deep_merge(
        &mut root,
        Value::Hash(vec![(
            Value::Str("en".into()),
            Value::Hash(vec![(
                Value::Str("number".into()),
                Value::Hash(vec![(Value::Str("nth".into()), Value::Hash(Vec::new()))]),
            )]),
        )]),
    );

    // gems/*/config/locales/en.yml and gems/plugins/*/config/locales/en.yml
    for parent in [base.join("gems"), base.join("gems/plugins")] {
        let mut paths: Vec<PathBuf> = Vec::new();
        if let Ok(entries) = fs::read_dir(&parent) {
            for entry in entries.flatten() {
                let p = entry.path().join("config/locales/en.yml");
                if p.is_file() {
                    paths.push(p);
                }
            }
        }
        paths.sort();
        for p in paths {
            let doc = yaml::decode(&fs::read_to_string(&p)?)?;
            deep_merge(&mut root, doc);
        }
    }

    for rel in ["config/locales/en.yml", "config/locales/locales.yml"] {
        let p = base.join(rel);
        if p.is_file() {
            let doc = yaml::decode(&fs::read_to_string(&p)?)?;
            deep_merge(&mut root, doc);
        }
    }

    let csv_path = base.join("config/locales/community.csv");
    if csv_path.is_file() {
        let text = fs::read_to_string(&csv_path)?;
        let mut lines = text.lines();
        if let Some(header) = lines.next() {
            let headers: Vec<&str> = header.split(',').collect();
            if let Some(en_idx) = headers.iter().position(|&h| h == "en") {
                let mut comm = Value::Hash(Vec::new());
                for row in lines {
                    if row.is_empty() {
                        continue;
                    }
                    let cells: Vec<&str> = row.split(',').collect();
                    let Some(&key) = cells.first() else {
                        continue;
                    };
                    if let Some(&url) = cells.get(en_idx)
                        && !url.is_empty()
                    {
                        hash_set(&mut comm, key.to_string(), Value::Str(url.to_string()));
                    }
                }
                deep_merge(
                    &mut root,
                    Value::Hash(vec![(
                        Value::Str("en".into()),
                        Value::Hash(vec![(Value::Str("community".into()), comm)]),
                    )]),
                );
            }
        }
    }

    Ok(root
        .get("en")
        .cloned()
        .unwrap_or_else(|| Value::Hash(Vec::new())))
}
