/*
  Standalone test for das_ring_inverse (Labrador has no ring inversion).

  Checks: a * a^{-1} == 1 for random uniform, ternary, binary (parity
  challenge) and scalar elements, and for prod_{j<1024} (rho*j - 1) with a
  binary rho; das_ring_inverse correctly reports failure for the zero element
  and for actual zero divisors of R_q = Z_q[X]/(X^N+1) (nonzero multiples of
  either of the two degree-N/2 irreducible factors, constructed explicitly
  via a square root of -1 mod q - this ring is R_q = F_{q^128} x F_{q^128}
  exactly because q = 5 (mod 8), i.e. -1 is a QR mod q).
*/
#include <stdio.h>
#include <stdint.h>
#include <string.h>

#include "data.h"
#include "polx.h"
#include "polz.h"
#include "das.h"

static int nfail = 0;

static void check(const char *what, int cond){
  printf("%s: %s\n", cond ? "PASS" : "FAIL", what);
  if(!cond) nfail++;
  fflush(stdout);
}

static int64_t modpow(int64_t a, uint64_t e, int64_t q){
  int64_t r = 1;
  a %= q; if(a<0) a += q;
  while(e){
    if(e & 1) r = (int64_t)(((__int128) r * a) % q);
    a = (int64_t)(((__int128) a * a) % q);
    e >>= 1;
  }
  return r;
}

/* a * b == 1 in R_q ? */
static int product_is_one(const polx a, const polx b){
  polx c, one;
  int64_t onebuf[N];
  int i;

  polx_mul(c, a, b);
  polx_refresh(c);

  for(i=0;i<N;i++) onebuf[i] = (i==0) ? 1 : 0;
  polx_fromint64vec(one, onebuf, 0);

  polx_sub(c, c, one);
  return polx_iszero(c);
}

int main(void){
  const int64_t Q = (int64_t) PS_Q;
  uint8_t seed[16] = {0};
  uint64_t nonce = 0;
  polx a, inv;
  int i, ret, allok;

  /* random uniform elements */
  allok = 1;
  for(i=0;i<20;i++){
    polx_almostuniform(a, seed, nonce++);
    ret = das_ring_inverse(inv, a);
    if(ret || !product_is_one(a, inv)) allok = 0;
  }
  check("a*a^-1 == 1 for 20 random uniform elements", allok);

  /* ternary elements */
  allok = 1;
  for(i=0;i<20;i++){
    polx_ternary(a, seed, nonce++);
    ret = das_ring_inverse(inv, a);
    if(ret || !product_is_one(a, inv)) allok = 0;
  }
  check("a*a^-1 == 1 for 20 random ternary elements", allok);

  /* binary elements, as used for the parity challenges */
  allok = 1;
  for(i=0;i<20;i++){
    polx b2;
    uint8_t h[16] = {0};
    h[0] = (uint8_t) i;
    das_derive_challenges(a, b2, h);
    ret = das_ring_inverse(inv, a);
    if(ret || !product_is_one(a, inv)) allok = 0;
    ret = das_ring_inverse(inv, b2);
    if(ret || !product_is_one(b2, inv)) allok = 0;
  }
  check("a*a^-1 == 1 for 40 binary challenge elements", allok);

  /* the real parity input: prod_{j<1024} (rho*j - 1) for a binary rho */
  {
    polx rho, gam, prod, den, one;
    uint8_t h[16] = {42};
    int j;

    das_derive_challenges(rho, gam, h);
    polx_monomial(one, 0, 1);
    polx_monomial(prod, 0, -1); /* j = 0 */
    for(j=1;j<1024;j++){
      polx_scale(den, rho, j);
      polx_sub(den, den, one);
      polx_mul(prod, prod, den);
      polx_refresh(prod);
    }
    ret = das_ring_inverse(inv, prod);
    check("prod_{j<1024} (rho*j - 1) is invertible for a binary rho",
          !ret && product_is_one(prod, inv));
  }

  /* pure scalar (degree-0) elements */
  allok = 1;
  for(i=1;i<=20;i++){
    int64_t buf[N];
    int j;
    for(j=0;j<N;j++) buf[j] = (j==0) ? i : 0;
    polx_fromint64vec(a, buf, 0);
    ret = das_ring_inverse(inv, a);
    if(ret || !product_is_one(a, inv)) allok = 0;
  }
  check("a*a^-1 == 1 for scalar elements 1..20", allok);

  /* the zero element must fail */
  {
    int64_t zerobuf[N] = {0};
    polx_fromint64vec(a, zerobuf, 0);
    ret = das_ring_inverse(inv, a);
    check("das_ring_inverse rejects the zero element", ret != 0);
  }

  /* zero divisors: since q = 5 (mod 8), X^N+1 = (X^(N/2)-r)(X^(N/2)+r) for
     r a square root of -1 mod q. g1 = X^(N/2)-r and g2 = X^(N/2)+r are
     themselves non-zero elements of R_q that are exactly the zero
     divisors of each field component - not invertible. */
  {
    int64_t r = modpow(2, ((uint64_t) Q - 1)/4, Q);
    int64_t check_r2 = (int64_t)(((__int128) r * r) % Q);
    check("sqrt(-1) mod q found correctly (r^2 == q-1)", check_r2 == Q-1);

    int64_t g1buf[N] = {0}, g2buf[N] = {0};
    g1buf[0] = (Q - r) % Q; g1buf[N/2] = 1;   /* X^(N/2) - r */
    g2buf[0] = r % Q;       g2buf[N/2] = 1;   /* X^(N/2) + r */

    polx_fromint64vec(a, g1buf, 0);
    ret = das_ring_inverse(inv, a);
    check("das_ring_inverse rejects g1 = X^(N/2) - r (a zero divisor)", ret != 0);

    polx_fromint64vec(a, g2buf, 0);
    ret = das_ring_inverse(inv, a);
    check("das_ring_inverse rejects g2 = X^(N/2) + r (a zero divisor)", ret != 0);
  }

  if(nfail){
    printf("\n%d check(s) FAILED\n", nfail);
    return 1;
  }
  printf("\nall checks PASSED\n");
  return 0;
}
