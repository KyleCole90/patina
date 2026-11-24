# frozen_string_literal: true
# Generates ground-truth JSON fixtures from Rails' Quizzes::SubmissionGrader.score_question
# across all 14 question types + edge cases, for differential testing against Rust.

require "json"

Quizzes::Preloader.preload_quiz_questions

def var_id(name)
  AssessmentQuestion.variable_id(name)
end

cases = []

def add_case(cases, name, question, params)
  q_indiff = question.deep_symbolize_keys
  expected = Quizzes::SubmissionGrader.score_question(q_indiff, params)
  # Normalize symbols to strings for JSON comparison
  cases << {
    name: name,
    question: question,
    params: params,
    expected: JSON.parse(expected.to_json)
  }
end

# 1. multiple_choice_question
mc_q = {
  "id" => 101,
  "question_type" => "multiple_choice_question",
  "points_possible" => 5,
  "answers" => [
    { "id" => 1001, "text" => "Correct", "weight" => 100 },
    { "id" => 1002, "text" => "Wrong", "weight" => 0 }
  ]
}
add_case(cases, "mc_correct", mc_q, { "question_101" => "1001" })
add_case(cases, "mc_wrong", mc_q, { "question_101" => "1002" })
add_case(cases, "mc_unknown_id", mc_q, { "question_101" => "9999" })
add_case(cases, "mc_blank_nil", mc_q, {})
add_case(cases, "mc_blank_undefined", mc_q, { "undefined_if_blank" => true })

# 2. true_false_question
tf_q = {
  "id" => 102,
  "question_type" => "true_false_question",
  "points_possible" => 2.5,
  "answers" => [
    { "id" => 2001, "text" => "True", "weight" => 100 },
    { "id" => 2002, "text" => "False", "weight" => 0 }
  ]
}
add_case(cases, "tf_correct", tf_q, { "question_102" => "2001" })
add_case(cases, "tf_wrong", tf_q, { "question_102" => "2002" })
add_case(cases, "tf_unanswered", tf_q, {})

# 3. missing_word_question
mw_q = {
  "id" => 103,
  "question_type" => "missing_word_question",
  "points_possible" => 3,
  "answers" => [
    { "id" => 3001, "text" => "Paris", "weight" => 100 },
    { "id" => 3002, "text" => "Rome", "weight" => 0 }
  ]
}
add_case(cases, "mw_correct", mw_q, { "question_103" => "3001" })
add_case(cases, "mw_wrong", mw_q, { "question_103" => "3002" })

# 4. multiple_answers_question (full, partial, docked, clamped at 0, custom dock, no partial credit, unanswered)
ma_q = {
  "id" => 104,
  "question_type" => "multiple_answers_question",
  "points_possible" => 6,
  "answers" => [
    { "id" => 4001, "text" => "A", "weight" => 100 },
    { "id" => 4002, "text" => "B", "weight" => 100 },
    { "id" => 4003, "text" => "C", "weight" => 0 },
    { "id" => 4004, "text" => "D", "weight" => 0 }
  ]
}
add_case(cases, "ma_all_correct", ma_q, {
  "question_104_answer_4001" => "1",
  "question_104_answer_4002" => "1",
  "question_104_answer_4003" => "0",
  "question_104_answer_4004" => "0"
})
add_case(cases, "ma_partial", ma_q, {
  "question_104_answer_4001" => "1",
  "question_104_answer_4002" => "0",
  "question_104_answer_4003" => "0",
  "question_104_answer_4004" => "0"
})
add_case(cases, "ma_partial_docked_zero", ma_q, {
  "question_104_answer_4001" => "1",
  "question_104_answer_4002" => "0",
  "question_104_answer_4003" => "1",
  "question_104_answer_4004" => "0"
})
add_case(cases, "ma_two_correct_one_wrong", ma_q, {
  "question_104_answer_4001" => "1",
  "question_104_answer_4002" => "1",
  "question_104_answer_4003" => "1",
  "question_104_answer_4004" => "0"
})
add_case(cases, "ma_overdocked_clamped", ma_q, {
  "question_104_answer_4001" => "0",
  "question_104_answer_4002" => "0",
  "question_104_answer_4003" => "1",
  "question_104_answer_4004" => "1"
})
add_case(cases, "ma_unanswered", ma_q, {})
add_case(cases, "ma_no_partial_credit", ma_q.merge("allow_partial_credit" => false), {
  "question_104_answer_4001" => "1",
  "question_104_answer_4002" => "0"
})
add_case(cases, "ma_custom_dock", ma_q.merge("incorrect_dock" => 1.5), {
  "question_104_answer_4001" => "1",
  "question_104_answer_4002" => "1",
  "question_104_answer_4003" => "1"
})

# 5. short_answer_question
sa_q = {
  "id" => 105,
  "question_type" => "short_answer_question",
  "points_possible" => 4,
  "answers" => [
    { "id" => 5001, "text" => "Salt Lake City", "weight" => 100 },
    { "id" => 5002, "text" => "A & B < C", "weight" => 100 },
    { "id" => 5003, "text" => "   ", "weight" => 100 }
  ]
}
add_case(cases, "sa_case_insensitive_trim", sa_q, { "question_105" => "  salt lake city  " })
add_case(cases, "sa_html_escape", sa_q, { "question_105" => "a & b < c" })
add_case(cases, "sa_wrong", sa_q, { "question_105" => "Denver" })
add_case(cases, "sa_wrong_undefined_if_blank", sa_q, { "question_105" => "Denver", "undefined_if_blank" => true })
add_case(cases, "sa_blank_ignored", sa_q, { "question_105" => "   " })
add_case(cases, "sa_nil", sa_q, {})

# 6. fill_in_multiple_blanks_question
fimb_q = {
  "id" => 106,
  "question_type" => "fill_in_multiple_blanks_question",
  "points_possible" => 10,
  "answers" => [
    { "id" => 6001, "blank_id" => "color", "text" => "blue", "weight" => 100 },
    { "id" => 6002, "blank_id" => "color", "text" => "cyan", "weight" => 100 },
    { "id" => 6003, "blank_id" => "animal", "text" => "dog", "weight" => 100 }
  ]
}
add_case(cases, "fimb_all_correct", fimb_q, {
  "question_106_#{var_id('color')}" => " Blue ",
  "question_106_#{var_id('animal')}" => "DOG"
})
add_case(cases, "fimb_partial", fimb_q, {
  "question_106_#{var_id('color')}" => "cyan",
  "question_106_#{var_id('animal')}" => "cat"
})
add_case(cases, "fimb_none_correct", fimb_q, {
  "question_106_#{var_id('color')}" => "red",
  "question_106_#{var_id('animal')}" => "cat"
})
add_case(cases, "fimb_unanswered", fimb_q, {})

# 7. multiple_dropdowns_question
md_q = {
  "id" => 107,
  "question_type" => "multiple_dropdowns_question",
  "points_possible" => 8,
  "answers" => [
    { "id" => 7001, "blank_id" => "b1", "text" => "right1", "weight" => 100 },
    { "id" => 7002, "blank_id" => "b1", "text" => "wrong1", "weight" => 0 },
    { "id" => 7003, "blank_id" => "b2", "text" => "right2", "weight" => 100 },
    { "id" => 7004, "blank_id" => "b2", "text" => "wrong2", "weight" => 0 }
  ]
}
add_case(cases, "md_all_correct", md_q, {
  "question_107_#{var_id('b1')}" => "7001",
  "question_107_#{var_id('b2')}" => "7003"
})
add_case(cases, "md_partial", md_q, {
  "question_107_#{var_id('b1')}" => "7001",
  "question_107_#{var_id('b2')}" => "7004"
})
add_case(cases, "md_unanswered", md_q, {})

# 8. matching_question (including duplicate right text!)
match_q = {
  "id" => 108,
  "question_type" => "matching_question",
  "points_possible" => 9,
  "answers" => [
    { "id" => 8001, "left" => "L1", "right" => "R1", "match_id" => 8101 },
    { "id" => 8002, "left" => "L2", "right" => "R2", "match_id" => 8102 },
    { "id" => 8003, "left" => "L3", "right" => "R1", "match_id" => 8103 }
  ]
}
add_case(cases, "match_all_correct", match_q, {
  "question_108_answer_8001" => "8101",
  "question_108_answer_8002" => "8102",
  "question_108_answer_8003" => "8103"
})
add_case(cases, "match_duplicate_right_swap", match_q, {
  "question_108_answer_8001" => "8103",
  "question_108_answer_8002" => "8102",
  "question_108_answer_8003" => "8101"
})
add_case(cases, "match_partial", match_q, {
  "question_108_answer_8001" => "8101",
  "question_108_answer_8002" => "8101",
  "question_108_answer_8003" => ""
})
add_case(cases, "match_unanswered", match_q, {})

# 9. numerical_question (exact, exact edge tolerance, percentage margin, precision, range reversed)
num_exact_q = {
  "id" => 109,
  "question_type" => "numerical_question",
  "points_possible" => 5,
  "answers" => [
    { "id" => 9001, "numerical_answer_type" => "exact_answer", "exact" => -11.7, "margin" => 0.02, "weight" => 100 }
  ]
}
add_case(cases, "num_exact_edge_neg", num_exact_q, { "question_109" => "-11.72" })
add_case(cases, "num_exact_out", num_exact_q, { "question_109" => "-11.73" })
add_case(cases, "num_exact_blank_str", num_exact_q, { "question_109" => "  " })
add_case(cases, "num_exact_nil", num_exact_q, {})
add_case(cases, "num_exact_commas", {
  "id" => 110,
  "question_type" => "numerical_question",
  "points_possible" => 5,
  "answers" => [
    { "id" => 9002, "numerical_answer_type" => "exact_answer", "exact" => 1234.5, "margin" => 0, "weight" => 100 }
  ]
}, { "question_110" => "1,234.5" })

num_pct_q = {
  "id" => 111,
  "question_type" => "numerical_question",
  "points_possible" => 5,
  "answers" => [
    { "id" => 9003, "numerical_answer_type" => "exact_answer", "exact" => 200, "margin" => "5%", "weight" => 100 }
  ]
}
add_case(cases, "num_pct_inside", num_pct_q, { "question_111" => "210" })
add_case(cases, "num_pct_outside", num_pct_q, { "question_111" => "211" })

num_prec_q = {
  "id" => 112,
  "question_type" => "numerical_question",
  "points_possible" => 5,
  "answers" => [
    { "id" => 9004, "numerical_answer_type" => "precision_answer", "approximate" => 1234.56, "precision" => 4, "weight" => 100 }
  ]
}
add_case(cases, "num_prec_match", num_prec_q, { "question_112" => "1234.99" })
add_case(cases, "num_prec_mismatch_digit", num_prec_q, { "question_112" => "1235.0" })
add_case(cases, "num_prec_mismatch_exp", num_prec_q, { "question_112" => "123.456" })

num_range_q = {
  "id" => 113,
  "question_type" => "numerical_question",
  "points_possible" => 5,
  "answers" => [
    { "id" => 9005, "numerical_answer_type" => "range_answer", "start" => 10, "end" => 5, "weight" => 100 }
  ]
}
add_case(cases, "num_range_in_reversed", num_range_q, { "question_113" => "7.5" })
add_case(cases, "num_range_out", num_range_q, { "question_113" => "11" })

# 10. calculated_question
calc_q = {
  "id" => 114,
  "question_type" => "calculated_question",
  "points_possible" => 4,
  "answer_tolerance" => "0.5",
  "answers" => [
    { "id" => 9101, "variables" => [{ "name" => "x", "value" => 4 }], "answer" => 8.0, "weight" => 100 }
  ]
}
add_case(cases, "calc_correct", calc_q, { "question_114" => "8.5" })
add_case(cases, "calc_wrong", calc_q, { "question_114" => "8.6" })
add_case(cases, "calc_pct_tol", calc_q.merge("answer_tolerance" => "10%"), { "question_114" => "7.2" })

# 11. essay_question
essay_q = {
  "id" => 115,
  "question_type" => "essay_question",
  "points_possible" => 10,
  "answers" => []
}
add_case(cases, "essay_plain", essay_q, { "question_115" => "My essay response." })
add_case(cases, "essay_empty", essay_q, {})

# 12. file_upload_question
fu_q = {
  "id" => 116,
  "question_type" => "file_upload_question",
  "points_possible" => 15,
  "answers" => []
}
add_case(cases, "fu_with_ids", fu_q, { "question_116" => ["42", "", "99"] })
add_case(cases, "fu_blank_only", fu_q, { "question_116" => ["", "  "] })
add_case(cases, "fu_nil", fu_q, {})

# 13. text_only_question
to_q = {
  "id" => 117,
  "question_type" => "text_only_question",
  "points_possible" => 0,
  "answers" => []
}
add_case(cases, "text_only", to_q, {})

# 14. unknown_question
unk_q = {
  "id" => 118,
  "question_type" => "something_else_question",
  "points_possible" => 5,
  "answers" => []
}
add_case(cases, "unknown_default", unk_q, {})
add_case(cases, "unknown_undefined_if_blank", unk_q, { "undefined_if_blank" => true })

puts "---QUIZ_GRADER_JSON_START---"
puts JSON.generate(cases)
