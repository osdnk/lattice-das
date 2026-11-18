/*
  Test for the DAS/Labrador integration: comkey[x] must depend only on x, not on the sequence of comkey_init
  calls that grew comkey to reach it.

  Grows comkey via three different call sequences and checks that
  wherever their ranges overlap, the contents agree bit-for-bit.
*/
#include <stdio.h>
#include "comkey.h"
#include "polx.h"

static int nfail = 0;

static void check(const char *what, int cond){
  printf("%s: %s\n", cond ? "PASS" : "FAIL", what);
  if(!cond) nfail++;
}

/* snapshot comkey[0:len] into a freshly-allocated dst, after growing
   comkey to at least len via comkey_init. */
static void snapshot(polxvec dst, size_t len){
  polxvec sv;

  comkey_init(len);
  polxvec_init(dst, len, 0);
  polxvec_init_subvec2(sv, comkey, 0, 1, len);
  polxvec_copy(dst, sv);
}

static int prefix_matches(const polxvec a, const polxvec b){
  size_t len;
  polxvec a_sv;
  polxvec diff;
  int iszero;

  len = MIN(a->len, b->len);
  polxvec_init_subvec2(a_sv, a, 0, 1, len);
  polxvec_init(diff, len, 0);
  polxvec_sub(diff, a_sv, b);
  iszero = polxvec_iszero(diff);
  polxvec_free(diff);
  return iszero;
}

int main(void){
  polxvec a, b, c;

  /* scenario A: grow directly to 160 in a single call */
  snapshot(a, 160);
  comkey_free();

  /* scenario B: grow incrementally with a different step pattern, to a
     different (smaller) final length that's a strict prefix of A's */
  comkey_init(32);
  comkey_init(64);
  snapshot(b, 96);
  comkey_free();

  /* scenario C: grow incrementally with yet another step pattern
     (odd, non-chunk-aligned requests) to the same final length as A */
  comkey_init(17);
  comkey_init(70);
  comkey_init(101);
  snapshot(c, 160);
  comkey_free();

  check("96-poly prefix matches across different growth patterns and "
        "different final lengths (A vs B)", prefix_matches(a, b));
  check("full 160-poly key matches across different growth step "
        "patterns to the same final length (A vs C)", prefix_matches(a, c));

  polxvec_free(a);
  polxvec_free(b);
  polxvec_free(c);

  if(nfail){
    printf("\n%d check(s) FAILED\n", nfail);
    return 1;
  }
  printf("\nall checks PASSED\n");
  return 0;
}
