/*
  Test for das_derive_challenges: rho and gamma are uniform binary ring
  elements, deterministic in the statement hash, distinct from each
  other, and sensitive to every bit of the hash.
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

/* centred coefficients of a polx */
static void coeffs(int64_t *out, const polx a){
  polz z;
  zz c;
  int i;

  polz_frompolx(z, a);
  polz_center(z);
  for(i=0;i<N;i++){
    polz_getcoeff(c, z, i);
    out[i] = int64_fromzz(c);
  }
}

static int equal(const polx a, const polx b){
  polx d;
  polx_sub(d, a, b);
  return polx_iszero(d);
}

int main(void){
  uint8_t h[16] = {1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16};
  polx rho, gam, rho2, gam2;
  int64_t c[N];
  long ones = 0, total = 0;
  int s, i, binary = 1, bitflip_ok = 1;

  das_derive_challenges(rho, gam, h);
  das_derive_challenges(rho2, gam2, h);
  check("deterministic in h", equal(rho, rho2) && equal(gam, gam2));
  check("rho != gamma", !equal(rho, gam));

  /* binary coefficients, and about half of them one, over 64 hashes */
  for(s=0;s<64;s++){
    uint8_t hs[16] = {0};
    hs[0] = (uint8_t) s; hs[15] = 0xA5;
    das_derive_challenges(rho2, gam2, hs);
    coeffs(c, rho2);
    for(i=0;i<N;i++){ if(c[i] != 0 && c[i] != 1) binary = 0; ones += c[i]; total++; }
    coeffs(c, gam2);
    for(i=0;i<N;i++){ if(c[i] != 0 && c[i] != 1) binary = 0; ones += c[i]; total++; }
  }
  check("every coefficient is 0 or 1", binary);
  /* 32768 fair bits: mean 16384, sd 90.5; allow 5 sd */
  printf("  ones: %ld of %ld\n", ones, total);
  check("fraction of ones is 1/2 within 5 sd", ones > 16384-453 && ones < 16384+453);

  /* every single-bit change of h changes both challenges */
  for(i=0;i<128;i++){
    uint8_t hf[16];
    memcpy(hf, h, 16);
    hf[i/8] ^= (uint8_t) (1 << (i%8));
    das_derive_challenges(rho2, gam2, hf);
    if(equal(rho, rho2) || equal(gam, gam2)) bitflip_ok = 0;
  }
  check("each of the 128 single-bit changes of h changes rho and gamma", bitflip_ok);

  if(nfail){
    printf("\n%d check(s) FAILED\n", nfail);
    return 1;
  }
  printf("\nall checks PASSED\n");
  return 0;
}
