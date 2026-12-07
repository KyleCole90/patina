// Dump ICU root collation elements (numeric on, tertiary, non-ignorable,
// normalization off: Canvas::ICU.collator) for every code point.
#include <unicode/ucol.h>
#include <unicode/ucoleitr.h>
#include <unicode/uchar.h>
#include <unicode/uset.h>
#include <unicode/ustring.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static UCollator *coll;
static void setup(void) {
  UErrorCode st = U_ZERO_ERROR;
  coll = ucol_open("en", &st);
  ucol_setAttribute(coll, UCOL_NORMALIZATION_MODE, UCOL_OFF, &st);
  ucol_setAttribute(coll, UCOL_NUMERIC_COLLATION, UCOL_ON, &st);
  ucol_setAttribute(coll, UCOL_STRENGTH, UCOL_TERTIARY, &st);
  ucol_setAttribute(coll, UCOL_ALTERNATE_HANDLING, UCOL_NON_IGNORABLE, &st);
  if (U_FAILURE(st)) { fprintf(stderr, "open %s\n", u_errorName(st)); exit(1); }
}
int main(int argc, char **argv) {
  setup();
  UErrorCode st = U_ZERO_ERROR;
  if (argc > 1 && !strcmp(argv[1], "ces")) {
    for (UChar32 c = 0; c <= 0x10FFFF; c++) {
      if (c >= 0xD800 && c <= 0xDFFF) continue;
      UChar buf[3]; int32_t len = 0; U16_APPEND_UNSAFE(buf, len, c);
      UCollationElements *it = ucol_openElements(coll, buf, len, &st);
      printf("%x %d %d %d", c, u_charType(c), u_getCombiningClass(c), u_charType(c) == U_DECIMAL_DIGIT_NUMBER ? u_charDigitValue(c) : -1);
      int32_t o;
      while ((o = ucol_next(it, &st)) != UCOL_NULLORDER) printf(" %08x", (uint32_t)o);
      printf("\n");
      ucol_closeElements(it);
    }
  } else if (argc > 1 && !strcmp(argv[1], "contractions")) {
    USet *con = uset_openEmpty(), *exp = uset_openEmpty();
    ucol_getContractionsAndExpansions(coll, con, exp, 1, &st);
    int n = uset_getItemCount(con);
    for (int i = 0; i < n; i++) {
      UChar32 a, b; UChar s[64]; int32_t l = uset_getItem(con, i, &a, &b, s, 64, &st);
      if (l == 0) { for (UChar32 c = a; c <= b; c++) printf("%x\n", c); continue; }
      for (int j = 0; j < l;) { UChar32 c; U16_NEXT(s, j, l, c); printf("%x ", c); }
      printf("\n");
    }
  } else if (argc > 1 && !strcmp(argv[1], "strces")) {
    // stdin: hex code points separated by spaces; stdout: the line, then CE halves
    char line[4096];
    while (fgets(line, sizeof line, stdin)) {
      line[strcspn(line, "\n")] = 0;
      UChar u[64]; int32_t ul = 0; char *p = line;
      while (*p) { unsigned c = strtoul(p, &p, 16); U16_APPEND_UNSAFE(u, ul, c); while (*p == ' ') p++; }
      UCollationElements *it = ucol_openElements(coll, u, ul, &st);
      printf("%s |", line);
      int32_t o;
      while ((o = ucol_next(it, &st)) != UCOL_NULLORDER) printf(" %08x", (uint32_t)o);
      printf("\n");
      ucol_closeElements(it);
    }
  } else if (argc > 1 && !strcmp(argv[1], "keys")) {
    // stdin: hex UTF-8 per line; stdout: hex key (without trailing 0)
    char line[65536];
    while (fgets(line, sizeof line, stdin)) {
      size_t n = strcspn(line, "\n"); line[n] = 0;
      char bytes[32768]; size_t bl = n / 2;
      for (size_t i = 0; i < bl; i++) { unsigned v; sscanf(line + 2*i, "%2x", &v); bytes[i] = v; }
      UChar u[32768]; int32_t ul; st = U_ZERO_ERROR;
      u_strFromUTF8(u, 32768, &ul, bytes, bl, &st);
      uint8_t key[65536]; int32_t kl = ucol_getSortKey(coll, u, ul, key, sizeof key);
      for (int32_t i = 0; i < kl - 1; i++) printf("%02x", key[i]);
      printf("\n");
    }
  }
  if (U_FAILURE(st)) { fprintf(stderr, "err %s\n", u_errorName(st)); return 1; }
  return 0;
}
