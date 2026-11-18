/*
  Test for das_append_parity, the code-membership constraint of the
  (g*N) x n_leaves table.

  Checks:
    1. das_parity_weights at a constant rho matches a scalar port of the
       Rust WeightCtx::fold (coefficient 0).
    1b. For 64 binary rho, the weights in phi equal the naive h_j.
    2. <phi, w> equals sum_r gamma^r sum_j h_j C_{r,j}, computed naively
       mod q, on an arbitrary table; offsets are i*k*g.
    3. An RS table satisfies the constraint and proves/verifies.
    4. One corrupted entry in any ring row is rejected; with gamma = 0 only
       ring row 0 is checked.
    5. st->h: reproducible, and changes with rho, gamma, m and g.
    6. rho = 1 fails and leaves the statement untouched.
*/
#include <stdio.h>
#include <stdint.h>
#include <inttypes.h>
#include <string.h>

#include "data.h"
#include "proofsystem.h"
#include "constraints.h"
#include "polz.h"
#include "das.h"
#include "dachshund.h"
#include "comkey.h"
#include "malloc.h"

static int nfail = 0;

static void check(const char *what, int cond){
  printf("%s: %s\n", cond ? "PASS" : "FAIL", what);
  if(!cond) nfail++;
  fflush(stdout);
}

/* ---- independent scalar mod-q arithmetic, for the reference fold ---- */

static uint64_t s_mulmod(uint64_t a, uint64_t b, uint64_t Q){
  return (uint64_t) (((__int128) a * (__int128) b) % (__int128) Q);
}

static uint64_t s_addmod(uint64_t a, uint64_t b, uint64_t Q){
  uint64_t r = a+b;
  return (r >= Q) ? r-Q : r;
}

static uint64_t s_submod(uint64_t a, uint64_t b, uint64_t Q){
  return (a >= b) ? a-b : a+Q-b;
}

static uint64_t s_powmod(uint64_t a, uint64_t e, uint64_t Q){
  uint64_t r = 1;
  a %= Q;
  while(e){
    if(e & 1) r = s_mulmod(r,a,Q);
    a = s_mulmod(a,a,Q);
    e >>= 1;
  }
  return r;
}

static uint64_t s_invmod(uint64_t a, uint64_t Q){
  return s_powmod(a, Q-2, Q);
}

/* splitmix64, for a small self-contained deterministic PRNG independent
   of Labrador's own AES-CTR sampling. */
static uint64_t splitmix64(uint64_t *state){
  uint64_t z = (*state += 0x9E3779B97F4A7C15ULL);
  z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
  z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
  return z ^ (z >> 31);
}

/* ---- naive ring arithmetic in Z_q[X]/(X^N+1), coefficients in [0,Q) ---- */

static void r_mul(uint64_t *r, const uint64_t *a, const uint64_t *b, uint64_t Q){
  uint64_t t[N];
  size_t i, j;

  for(i=0;i<N;i++) t[i] = 0;
  for(i=0;i<N;i++){
    if(!a[i]) continue;
    for(j=0;j<N;j++){
      uint64_t p = s_mulmod(a[i], b[j], Q);
      if(i+j < N) t[i+j] = s_addmod(t[i+j], p, Q);
      else t[i+j-N] = s_submod(t[i+j-N], p, Q);
    }
  }
  for(i=0;i<N;i++) r[i] = t[i];
}

/*
  Reference port of rs-encode/src/rs_encode.rs's WeightCtx::fold, for a
  CONSTANT scalar rho_c. v[] and jd[] must already hold v_j and j^d for
  j in [0, ell).
*/
static void reference_fold(uint64_t *h, uint64_t rho_c, uint64_t d,
                            const int64_t *v, const int64_t *jd, size_t ell, uint64_t Q)
{
  uint64_t rho_d, degenerate;
  size_t j;

  rho_d = s_powmod(rho_c, d, Q);
  degenerate = d % Q;

  for(j=0;j<ell;j++){
    uint64_t base = s_mulmod(rho_c, j, Q);
    uint64_t numer = s_submod(s_mulmod(rho_d, (uint64_t) jd[j], Q), 1, Q);
    uint64_t denom = s_submod(base, 1, Q);
    uint64_t r = (denom == 0) ? degenerate : s_mulmod(numer, s_invmod(denom, Q), Q);
    h[j] = s_mulmod((uint64_t) v[j], r, Q);
  }
}

/* centred polx -> [0,Q) coefficient array */
static void polx_to_u64(uint64_t *out, const polx a, uint64_t Q){
  polz z;
  zz c;
  int64_t x;
  int i;

  polz_frompolx(z, a);
  polz_center(z);
  for(i=0;i<N;i++){
    polz_getcoeff(c, z, i);
    x = int64_fromzz(c);
    if(x < 0) x += (int64_t) Q;
    out[i] = (uint64_t) x;
  }
}

/* sizes of the small instance */
#define TNL 16             /* n_leaves = code length */
#define TM (TNL/2)         /* dimension */
#define TG 4               /* ring rows */
#define TK 4
#define TB 1024
#define TKG (TK*TG)

static void init_stmt(statement st){
  size_t i;

  statement_init(st, TNL, TNL);
  for(i=0;i<TNL;i++){
    st->n[i] = TKG;
    st->normsq[i] = (uint64_t) TKG*N*(TB/2)*(TB/2);
    /* the das benchmark's leaf bound */
    st->normsq_req[i] = 304204627573060ULL;
    st->normty[i] = L2APPROX;
  }
  rqcnstset_init(st->rqcnst, 1, 0);
  st->rqcnst->nsparse = 0; /* rqcnstset_init sizes the allocation; das_append_parity appends starting from the current count, matching py_append_constraint's convention */
  zqcnstset_init(st->zqcnst, 0, 0, 0, 0, 0);
  memset(st->h, 0, 16);
}

static void alloc_wt(witness wt){
  size_t i;

  witness_init(wt, TNL, TNL);
  for(i=0;i<TNL;i++) wt->n[i] = TKG;
  wt->s[0] = _aligned_alloc(64, TNL*TKG*sizeof(poly));
  for(i=1;i<TNL;i++) wt->s[i] = &wt->s[i-1][wt->n[i-1]];
}

/* (g*N) x TNL table; every field row a random degree-<TM polynomial at 0..TNL-1 */
static uint64_t *rs_table(uint64_t seed, uint64_t Q){
  uint64_t *C = _malloc((size_t) TG*N*TNL*sizeof(uint64_t));
  size_t row, j, c;

  for(row=0;row<(size_t) TG*N;row++){
    uint64_t coeff[TM];
    for(c=0;c<TM;c++) coeff[c] = splitmix64(&seed) % Q;
    for(j=0;j<TNL;j++){
      uint64_t acc = 0, jp = 1;
      for(c=0;c<TM;c++){
        acc = s_addmod(acc, s_mulmod(coeff[c], jp, Q), Q);
        jp = s_mulmod(jp, j, Q);
      }
      C[row*TNL+j] = acc;
    }
  }
  return C;
}

int main(void){
  const uint64_t Q = PS_Q;
  const size_t TD = TNL - TM;
  int64_t v[TNL], jd[TNL];
  size_t i, j, r;
  uint8_t seed[16] = {7};
  polx rho, gam;

  /* v_j and j^d from the direct formulas */
  {
    uint64_t fact[TNL], invfact[TNL];
    fact[0]=1;
    for(i=1;i<TNL;i++) fact[i]=s_mulmod(fact[i-1],i,Q);
    invfact[TNL-1]=s_invmod(fact[TNL-1],Q);
    for(i=TNL-1;i>0;i--) invfact[i-1]=s_mulmod(invfact[i],i,Q);
    for(i=0;i<TNL;i++){
      uint64_t x = s_mulmod(invfact[i], invfact[TNL-1-i], Q);
      v[i] = (int64_t) (((TNL-1-i)&1) ? Q-x : x);
    }
    for(j=0;j<TNL;j++) jd[j] = (int64_t) s_powmod(j, TD, Q);
  }

  /* -------- check 1: constant-rho cross-check against fold -------- */
  {
    uint64_t rho_c, href[TNL];
    polx rho_const, rho_d_const, *hbuf;
    int ret, allok;

    /* heap-allocated: struct polx_str needs 64-byte alignment */
    hbuf = _aligned_alloc(64, TNL*sizeof(polx));

    rho_c = 12345;
    polx_monomial(rho_const, 0, (int64_t) rho_c);
    polx_monomial(rho_d_const, 0, (int64_t) s_powmod(rho_c, TD, Q));

    ret = das_parity_weights(hbuf, rho_const, rho_d_const, v, jd, 0, TNL);
    check("das_parity_weights succeeds at a constant rho", ret == 0);

    reference_fold(href, rho_c, TD, v, jd, TNL, Q);

    allok = 1;
    for(j=0;j<TNL;j++){
      uint64_t c[N];
      polx_to_u64(c, hbuf[j], Q);
      if(c[0] != href[j]) allok = 0;
    }
    check("das_parity_weights matches the scalar fold reference "
          "at constant rho (coefficient 0)", allok);
    free(hbuf);
  }

  /* -------- check 1b: phi of a g = 1 constraint against the naive h_j,
     for 64 binary rho (squaring powers of rho is close to the CRT range
     limit) -------- */
  {
    const size_t RN = 64, RD = RN - RN/2;
    uint64_t vr[RN];
    size_t trial, nbad = 0, u, a;

    {
      uint64_t fact[RN], invfact[RN];
      fact[0]=1;
      for(i=1;i<RN;i++) fact[i]=s_mulmod(fact[i-1],i,Q);
      invfact[RN-1]=s_invmod(fact[RN-1],Q);
      for(i=RN-1;i>0;i--) invfact[i-1]=s_mulmod(invfact[i],i,Q);
      for(i=0;i<RN;i++){
        uint64_t x = s_mulmod(invfact[i], invfact[RN-1-i], Q);
        vr[i] = ((RN-1-i)&1) ? Q-x : x;
      }
    }

    for(trial=0; trial<64; trial++){
      uint8_t hs[16] = {0};
      polx r1, g1;
      statement s1;
      uint64_t rc[N];
      int bad = 0;

      hs[0] = (uint8_t) trial; hs[15] = 0x77;
      das_derive_challenges(r1, g1, hs);
      polx_to_u64(rc, r1, Q);

      statement_init(s1, RN, RN);
      for(i=0;i<RN;i++){ s1->n[i] = TK; s1->normsq[i] = 1; s1->normty[i] = L2APPROX; }
      rqcnstset_init(s1->rqcnst, 1, 0);
      s1->rqcnst->nsparse = 0;
      zqcnstset_init(s1->zqcnst, 0, 0, 0, 0, 0);
      memset(s1->h, 0, 16);
      if(das_append_parity(s1, RN, 1, RN/2, TB, TK, r1, g1) != 0) bad = 1;

      /* phi[j][0] = h_j; naive h_j = v_j sum_{a<d} (rho j)^a */
      for(j=0;j<RN && !bad;j++){
        uint64_t base[N], term[N], sum[N], got[N];
        polx pe;
        for(u=0;u<N;u++){ base[u] = s_mulmod(rc[u], j, Q); term[u] = (u == 0); sum[u] = 0; }
        for(a=0;a<RD;a++){
          for(u=0;u<N;u++) sum[u] = s_addmod(sum[u], term[u], Q);
          r_mul(term, term, base, Q);
        }
        for(u=0;u<N;u++) sum[u] = s_mulmod(sum[u], vr[j], Q);
        polx_frompolxvec(pe, s1->rqcnst->sparse[0]->lin->phi[j], 0);
        polx_to_u64(got, pe, Q);
        if(memcmp(got, sum, sizeof(sum))) bad = 1;
      }
      if(bad) nbad++;
      statement_free(s1);
    }
    check("h_j(rho) equals the naive weights for 64 binary rho at n = 64 "
          "(rho^d and products exact, no CRT wrap)", nbad == 0);
  }

  das_derive_challenges(rho, gam, seed);

  /* -------- check 2: phi vs naive S, arbitrary table -------- */
  {
    uint64_t *C = _malloc((size_t) TG*N*TNL*sizeof(uint64_t));
    uint64_t rhoc[N], gamc[N], hn[TNL][N], gp[TG][N], S[N], tmp[N], tmp2[N];
    uint64_t st_ = 5, got[N];
    witness wt;
    statement st;
    sparsecnst *cnst;
    polx acc, prod, w;
    int offs_ok = 1;

    for(i=0;i<(size_t) TG*N*TNL;i++) C[i] = splitmix64(&st_) % Q;

    polx_to_u64(rhoc, rho, Q);
    polx_to_u64(gamc, gam, Q);

    /* h_j = v_j * sum_{a<d} (rho j)^a, by plain ring products */
    for(j=0;j<TNL;j++){
      uint64_t base[N], term[N], sum[N];
      size_t a, u;
      for(u=0;u<N;u++){ base[u] = s_mulmod(rhoc[u], j, Q); term[u] = (u == 0); sum[u] = 0; }
      for(a=0;a<TD;a++){
        for(u=0;u<N;u++) sum[u] = s_addmod(sum[u], term[u], Q);
        r_mul(term, term, base, Q);
      }
      for(u=0;u<N;u++) hn[j][u] = s_mulmod(sum[u], (uint64_t) v[j], Q);
    }
    /* gamma^r */
    for(i=0;i<N;i++) gp[0][i] = (i == 0);
    for(r=1;r<TG;r++) r_mul(gp[r], gp[r-1], gamc, Q);

    /* S = sum_r gamma^r sum_j h_j C_{r,j}, C_{r,j} coefficient u = C[(r*N+u)*TNL + j] */
    for(i=0;i<N;i++) S[i] = 0;
    for(r=0;r<TG;r++){
      uint64_t sr[N];
      size_t u;
      for(u=0;u<N;u++) sr[u] = 0;
      for(j=0;j<TNL;j++){
        uint64_t col[N];
        for(u=0;u<N;u++) col[u] = C[(r*N+u)*TNL + j];
        r_mul(tmp, hn[j], col, Q);
        for(u=0;u<N;u++) sr[u] = s_addmod(sr[u], tmp[u], Q);
      }
      r_mul(tmp2, gp[r], sr, Q);
      for(u=0;u<N;u++) S[u] = s_addmod(S[u], tmp2[u], Q);
    }

    alloc_wt(wt);
    das_load_leaves(wt, C, TNL, TNL, TB, TK, TG);
    init_stmt(st);
    check("das_append_parity succeeds", das_append_parity(st, TNL, TG, TM, TB, TK, rho, gam) == 0);

    /* <phi, w> = sum_i sum_e phi[i][e] * s[i][e] */
    cnst = &st->rqcnst->sparse[0];
    polx_monomial(acc, 0, 0);
    for(i=0;i<TNL;i++){
      size_t e;
      if((*cnst)->lin->off[i] != i*TKG) offs_ok = 0;
      for(e=0;e<TKG;e++){
        polx pe;
        polx_frompolxvec(pe, (*cnst)->lin->phi[i], e);
        polx_frompoly(w, wt->s[i][e], 0.25*TB*TB);
        polx_mul(prod, pe, w);
        polx_add(acc, acc, prod);
        polx_refresh(acc);
      }
    }
    polx_to_u64(got, acc, Q);
    check("phi offsets are i*k*g (the hash constraints' leaf layout)", offs_ok);
    check("<phi, w> equals the naive sum_r gamma^r sum_j h_j C_{r,j} "
          "on an arbitrary table", memcmp(got, S, sizeof(S)) == 0);
    {
      int nz = 0;
      for(i=0;i<N;i++) if(S[i]) nz = 1;
      check("(and that sum is non-zero for the arbitrary table)", nz);
    }

    statement_free(st);
    witness_free(wt);
    free(C);
  }

  /* -------- checks 3-6: real codeword -------- */
  {
    uint64_t *C = rs_table(42, Q);
    witness wt;
    statement st;

    alloc_wt(wt);
    das_load_leaves(wt, C, TNL, TNL, TB, TK, TG);
    init_stmt(st);
    check("das_append_parity succeeds on an RS table",
          das_append_parity(st, TNL, TG, TM, TB, TK, rho, gam) == 0);
    check("real RS table verifies against the parity constraint (zero sum)",
          verify(st, wt));

    /* statement hash */
    {
      static const uint8_t zero16[16] = {0};
      uint8_t seed2[16] = {8};
      polx rho2, gam2, gamflip;
      statement stv;
      int which, same = 0, d_rho = 0, d_gam = 0, d_m = 0, d_g = 0;

      check("das_append_parity absorbs the constraint into st->h",
            memcmp(st->h, zero16, 16) != 0);

      das_derive_challenges(rho2, gam2, seed2);
      /* gamma with coefficient 0 flipped, rho unchanged */
      {
        polx one;
        uint64_t gc[N];
        polx_to_u64(gc, gam, Q);
        polx_monomial(one, 0, gc[0] ? -1 : 1);
        polx_add(gamflip, gam, one);
      }

      for(which=0; which<5; which++){
        init_stmt(stv);
        switch(which){
          case 0: das_append_parity(stv, TNL, TG, TM, TB, TK, rho, gam);
                  same = !memcmp(stv->h, st->h, 16); break;
          case 1: das_append_parity(stv, TNL, TG, TM, TB, TK, rho2, gam);
                  d_rho = !!memcmp(stv->h, st->h, 16); break;
          case 2: das_append_parity(stv, TNL, TG, TM, TB, TK, rho, gamflip);
                  d_gam = !!memcmp(stv->h, st->h, 16); break;
          case 3: das_append_parity(stv, TNL, TG, TM-1, TB, TK, rho, gam);
                  d_m = !!memcmp(stv->h, st->h, 16); break;
          case 4: das_append_parity(stv, TNL, TG/2, TM, TB, TK, rho, gam);
                  d_g = !!memcmp(stv->h, st->h, 16); break;
        }
        statement_free(stv);
      }
      check("a witness-free rebuild gives the same st->h", same);
      check("a different rho gives a different st->h", d_rho);
      check("a different gamma (one bit) gives a different st->h", d_gam);
      check("a different m gives a different st->h", d_m);
      check("a different g gives a different st->h", d_g);
    }

    /* rho = 1: the denominator rho*1 - 1 vanishes */
    {
      statement stf;
      polx rho_one;
      uint8_t h_before[16];
      int ret;

      init_stmt(stf);
      memset(stf->h, 0x5C, 16);
      memcpy(h_before, stf->h, 16);
      polx_monomial(rho_one, 0, 1);
      ret = das_append_parity(stf, TNL, TG, TM, TB, TK, rho_one, gam);
      check("das_append_parity reports a weight-inversion failure (rho = 1)", ret != 0);
      check("...and appends nothing and leaves st->h unchanged",
            stf->rqcnst->nsparse == 0 && memcmp(stf->h, h_before, 16) == 0);
      statement_free(stf);
    }

    /* full proof round trip */
    {
      dch_pack_params pp;
      dch_pack_proof pi;
      size_t pibits;
      int ok;

      ok = !dch_pack_params_gen(pp, &pibits, st, 0);
      check("dch_pack_params_gen finds parameters", ok);
      if(ok){
        dch_pack_prove(pi, st, wt, pp);
        check("dch_pack_verify accepts the honest proof",
              dch_pack_verify(st, pp, pi));
        dch_pack_proof_free(pi);
        dch_pack_params_free(pp);
      }
    }

    /* one corrupted entry in every ring row, at coefficient 0 and N-1 */
    {
      int allrej = 1;
      size_t u2;
      for(r=0;r<TG;r++){
        for(u2=0;u2<2;u2++){
          size_t u = u2 ? N-1 : 0;
          size_t idx = (r*N+u)*TNL + (r*5 + u2) % TNL;
          uint64_t old = C[idx];
          C[idx] = (old+1) % Q;
          das_load_leaves(wt, C, TNL, TNL, TB, TK, TG);
          if(verify(st, wt)) allrej = 0;
          C[idx] = old;
        }
      }
      das_load_leaves(wt, C, TNL, TNL, TB, TK, TG);
      check("one corrupted entry in any ring row (coeff 0 or N-1) is rejected", allrej);
      check("(restored table verifies again)", verify(st, wt));
    }

    /* gamma = 0: S = s_0 only; row 1 corruption accepted, row 0 rejected */
    {
      statement s0;
      polx zero;
      size_t idx1 = (1*N+3)*TNL + 2, idx0 = (0*N+3)*TNL + 2;
      int acc1, acc0;

      polx_monomial(zero, 0, 0);
      init_stmt(s0);
      das_append_parity(s0, TNL, TG, TM, TB, TK, rho, zero);
      C[idx1] = (C[idx1]+1) % Q;
      das_load_leaves(wt, C, TNL, TNL, TB, TK, TG);
      acc1 = verify(s0, wt);
      C[idx1] = (C[idx1]+Q-1) % Q;
      C[idx0] = (C[idx0]+1) % Q;
      das_load_leaves(wt, C, TNL, TNL, TB, TK, TG);
      acc0 = verify(s0, wt);
      C[idx0] = (C[idx0]+Q-1) % Q;
      check("gamma = 0: a corruption in ring row 1 is accepted (rows enter via gamma^r)", acc1);
      check("gamma = 0: a corruption in ring row 0 is still rejected", !acc0);
      statement_free(s0);
    }

    statement_free(st);
    witness_free(wt);
    free(C);
  }

  if(nfail){
    printf("\n%d check(s) FAILED\n", nfail);
    return 1;
  }
  printf("\nall checks PASSED\n");
  return 0;
}
