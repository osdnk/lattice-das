/*
  Test for das_load_leaves: its output must match a frozen golden vector
  (test_das_load_leaves_golden.h, from an earlier reference
  implementation) bit-for-bit, and the leaves must be a witness Labrador's
  verify() accepts.
*/
#include <stdio.h>
#include <stdint.h>
#include <string.h>

#include "data.h"
#include "proofsystem.h"
#include "das.h"
#include "malloc.h"
#include "test_das_load_leaves_golden.h"

static int nfail = 0;

static void check(const char *what, int cond){
  printf("%s: %s\n", cond ? "PASS" : "FAIL", what);
  if(!cond) nfail++;
}

static int leaf_matches_golden(const poly *leaf, const int16_t *golden, size_t npolys){
  size_t p, r;

  for(p=0;p<npolys;p++){
    for(r=0;r<GOLDEN_N;r++){
      if(leaf[p]->c[r] != golden[p*GOLDEN_N + r]){
        fprintf(stderr, "  mismatch at poly %zu coeff %zu: got %d, want %d\n",
                p, r, leaf[p]->c[r], golden[p*GOLDEN_N + r]);
        return 0;
      }
    }
  }
  return 1;
}

int main(void){
  witness wt;
  statement ist;
  size_t i, nn, witness_len;
  uint64_t norm_sq_bound;

  witness_len = GOLDEN_K * GOLDEN_G;
  nn = GOLDEN_N_LEAVES * witness_len;

  witness_init(wt, GOLDEN_N_LEAVES, GOLDEN_N_LEAVES);
  for(i=0;i<GOLDEN_N_LEAVES;i++){
    wt->n[i] = witness_len;
  }
  wt->s[0] = _aligned_alloc(64, nn * sizeof(poly));
  for(i=1;i<GOLDEN_N_LEAVES;i++){
    wt->s[i] = &wt->s[i-1][wt->n[i-1]];
  }

  /* golden_C stores the symbol of leaf i, ring row j, coefficient r at
     [r*GOLDEN_L + i*GOLDEN_G + j]; move it to the (g*N) x n_leaves table */
  {
    uint64_t *tall = _malloc((size_t) GOLDEN_G*GOLDEN_N*GOLDEN_N_LEAVES*sizeof(uint64_t));
    size_t r, j, ii;

    for(r=0;r<GOLDEN_N;r++)
      for(ii=0;ii<GOLDEN_N_LEAVES;ii++)
        for(j=0;j<GOLDEN_G;j++)
          tall[(j*GOLDEN_N + r)*GOLDEN_N_LEAVES + ii] =
            golden_C[r*GOLDEN_L + ii*GOLDEN_G + j];

    das_load_leaves(wt, tall, GOLDEN_N_LEAVES, GOLDEN_N_LEAVES, GOLDEN_B, GOLDEN_K, GOLDEN_G);

    check("leaf 0 matches the golden output",
          leaf_matches_golden(wt->s[0], golden_w0, witness_len));
    check("leaf 1 matches the golden output",
          leaf_matches_golden(wt->s[1], golden_w1, witness_len));

    /* the client path: one column downloaded as g*N contiguous values */
    {
      witness wc;
      uint64_t *col = _malloc((size_t) GOLDEN_G*GOLDEN_N*sizeof(uint64_t));
      size_t u;

      witness_init(wc, 1, 1);
      wc->n[0] = witness_len;
      wc->s[0] = _aligned_alloc(64, witness_len*sizeof(poly));
      for(u=0;u<(size_t) GOLDEN_G*GOLDEN_N;u++) col[u] = tall[u*GOLDEN_N_LEAVES + 1];
      das_load_leaves(wc, col, 1, 1, GOLDEN_B, GOLDEN_K, GOLDEN_G);
      check("a single downloaded column (ncols = 1) decomposes to leaf 1",
            leaf_matches_golden(wc->s[0], golden_w1, witness_len));
      witness_free(wc);
      free(col);
    }
    free(tall);
  }

  /* edge values: every symbol must recombine exactly, with balanced digits */
  {
    const uint64_t Q = PS_Q;
    uint64_t vals[64];
    size_t nv = 0, a, t, u;
    int ok = 1;
    witness we;
    uint64_t *col;
    uint64_t bt = 1;

    vals[nv++] = 0; vals[nv++] = 1; vals[nv++] = Q-1; vals[nv++] = Q-2;
    for(t=0;t<GOLDEN_K;t++){
      uint64_t edge = bt*(GOLDEN_B/2);
      int64_t dlt;
      for(dlt=-2; dlt<=2; dlt++){
        int64_t x = (int64_t) edge + dlt;
        if(x >= 0 && (uint64_t) x < Q && nv < 64) vals[nv++] = (uint64_t) x;
      }
      bt *= GOLDEN_B;
    }

    witness_init(we, 1, 1);
    we->n[0] = GOLDEN_K;
    we->s[0] = _aligned_alloc(64, GOLDEN_K*sizeof(poly));
    col = _malloc(GOLDEN_N*sizeof(uint64_t));
    for(a=0;a<nv;a++){
      for(u=0;u<GOLDEN_N;u++) col[u] = vals[a];
      das_load_leaves(we, col, 1, 1, GOLDEN_B, GOLDEN_K, 1);
      for(u=0;u<GOLDEN_N;u++){
        int64_t acc = 0, p = 1;
        for(t=0;t<GOLDEN_K;t++){
          int16_t dg = we->s[0][t]->c[u];
          if(dg < -(int)GOLDEN_B/2 || dg >= (int)GOLDEN_B/2) ok = 0;
          acc += dg*p;
          p *= GOLDEN_B;
        }
        if(acc != (int64_t) vals[a]) ok = 0;
      }
    }
    check("edge values (0, 1, q-1, q-2, carry boundaries) recombine exactly "
          "with digits in [-b/2, b/2)", ok);
    witness_free(we);
    free(col);
  }

  /* real das_load_leaves-produced leaves, declared with the honest
     norm_sq_bound formula (witness_len*N*(b/2)^2) and no constraints at
     all, and verify() must accept them as well-formed. */
  norm_sq_bound = (uint64_t) witness_len * GOLDEN_N *
                  (GOLDEN_B/2) * (GOLDEN_B/2);

  statement_init(ist, GOLDEN_N_LEAVES, GOLDEN_N_LEAVES);
  for(i=0;i<GOLDEN_N_LEAVES;i++){
    ist->n[i] = witness_len;
    ist->normsq[i] = norm_sq_bound;
    ist->normty[i] = L2EXACT;
  }
  rqcnstset_init(ist->rqcnst, 0, 0);
  zqcnstset_init(ist->zqcnst, 0, 0, 0, 0, 0);

  check("das_load_leaves' output verifies against the honest norm_sq_bound",
        verify(ist, wt));

  statement_free(ist);
  witness_free(wt);

  if(nfail){
    printf("\n%d check(s) FAILED\n", nfail);
    return 1;
  }
  printf("\nall checks PASSED\n");
  return 0;
}
