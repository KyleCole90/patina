# Sorted strings per ICU-70-tailored Canvas locale, as Canvas::ICU sorts them
# (sort_by collation_key). Run with rails runner; the Rust test checks icu4x agrees.
# Output: "locale<TAB>hex(utf8)<TAB>=|<" (= when its key equals the previous one).
srand(25)
pool = %w[a b c d e h l n o s t u z A C E L N O S Z å ä ö ø æ Å Ä Ö Ø Æ č š ž ł ñ ü ő ű ç ğ ı İ ş é è ê ë à ì ò ù ý ÿ ð þ ß œ ď ť ň ř ů ą ę ś ź ż ć ă â î ș ț ơ ư đ ạ ả ấ ầ ẩ ẫ ậ]
pool += ["ch", "Ch", "ll", "cs", "dz", "dzs", "ny", "aa", "Aa", "gy", "ly", "sz", "zs", "ty", "rr", "ng", "ph", "th", "dd", "ff"]
pool += %w[0 1 2 9 10 007 42 - _ . ' ( ) & ! ?] + [" ", "  "]
pool += %w[α β Ω ж Ж ё е я ї є ґ і а б ئ ب ت ي ک گ ی ۀ א ב ש ת क ख ग ॐ ก ข ฃ เ แ ไ Ա բ ւ ա あ い ア イ か が カ ガ ー ゝ 日 本 一 二 中 文 汉 字 漢 김 이 박 가 나 다 ㄱ ㅏ 金 李 朴]
locs = %w[ar cy da el es fa fi fr-CA he hi hu hy is ja ko nb nn pl ru sl sv th tr uk vi zh-Hans zh-Hant]
strings = Array.new(220) { Array.new(1 + rand(4)) { pool.sample }.join }
strings += pool
strings.uniq!
locs.each do |l|
  c = Canvas::ICU.collator(l.to_sym)
  prev = nil
  strings.map { |s| [c.collation_key(s), s] }.sort.each do |k, s|
    puts [l, s.unpack1("H*"), k == prev ? "=" : "<"].join("\t")
    prev = k
  end
end
