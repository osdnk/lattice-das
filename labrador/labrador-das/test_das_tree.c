/*
  Test for the DAS Merkle tree (das_tree_build/das_tree_path/
  das_tree_verify_path) and its hash commitment constraints
  (das_append_hash_cnst).

  Part A exercises the tree/path machinery on random leaves:
  determinism, every leaf's path
  verifies, a tampered sibling/leaf is rejected, one hash cross-checked
  against a direct computation, and smpl_verify (verify()) on the hash
  constraints.

  Part B is the full thing end to end with a real RS codeword (a
  (g*N) x n_leaves table): tree -> rt -> hash constraints -> binary
  rho, gamma derived from st->h -> parity constraint ->
  dch_pack_prove/verify, plus an independently-built verifier statement
  (no witness) that must produce the same st->h and accept the proof.
*/
#include <stdio.h>
#include <stdint.h>
#include <string.h>

#include "data.h"
#include "proofsystem.h"
#include "constraints.h"
#include "polz.h"
#include "comkey.h"
#include "das.h"
#include "dachshund.h"
#include "malloc.h"

static int nfail = 0;

static void check(const char *what, int cond){
  printf("%s: %s\n", cond ? "PASS" : "FAIL", what);
  if(!cond) nfail++;
  fflush(stdout);
}

#define TNLEAVES 8
#define TG 4
#define TK 4
#define TB 1024
#define TKG (TK*TG)
#define TM (TNLEAVES/2)       /* RS dimension; code length = TNLEAVES */
#define TROWS (TG*N)          /* field rows of the (g*N) x n_leaves table */
#define TO1 0
#define TO0 24

static uint64_t splitmix64(uint64_t *state){
  uint64_t z = (*state += 0x9E3779B97F4A7C15ULL);
  z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
  z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
  return z ^ (z >> 31);
}

static uint64_t s_mulmod(uint64_t a, uint64_t b, uint64_t Q){
  return (uint64_t) (((__int128) a * (__int128) b) % (__int128) Q);
}
static uint64_t s_addmod(uint64_t a, uint64_t b, uint64_t Q){
  uint64_t r = a+b;
  return (r >= Q) ? r-Q : r;
}

static void alloc_witness(witness wt, size_t nvec, const size_t *lens){
  size_t i, nn = 0;
  witness_init(wt, nvec, nvec);
  for(i=0;i<nvec;i++){ wt->n[i] = lens[i]; nn += lens[i]; }
  wt->s[0] = _aligned_alloc(64, nn*sizeof(poly));
  for(i=1;i<nvec;i++) wt->s[i] = &wt->s[i-1][wt->n[i-1]];
}

static void random_leaves(witness wt, uint8_t seed[16], uint64_t *nonce){
  size_t i;
  for(i=0;i<TNLEAVES;i++){
    polyvec_ternary(wt->s[i], 1, TKG, seed, (*nonce)++);
  }
}

static size_t test_nlevels(size_t n_leaves){
  size_t nlevels = 0, t = n_leaves;
  while(t > 1){ nlevels++; t >>= 1; }
  return nlevels;
}

int main(void){
  size_t nvec = 3*TNLEAVES-2;
  size_t lens[3*TNLEAVES-2];
  size_t i;
  uint8_t seed[16] = {3};
  uint64_t nonce = 0;

  for(i=0;i<TNLEAVES;i++) lens[i] = TKG;
  for(i=TNLEAVES;i<nvec;i++) lens[i] = DAS_HASH_DIG;

  /* the tree's matrices live in das_key; comkey (LaBRADOR's own key) is
     grown on demand by the prover */
  das_key_init(TO0+TKG > TO1+2*DAS_HASH_DIG ? TO0+TKG : TO1+2*DAS_HASH_DIG);

  /* ---- Part A: tree/path machinery on random leaves ---- */
  {
    witness wt, wt2;
    polxvec rt, rt2;
    size_t leaf_idx;

    alloc_witness(wt, nvec, lens);
    random_leaves(wt, seed, &nonce);

    polxvec_init(rt, DAS_HASH_RANK, 1);
    das_tree_build(wt, TKG, TO0, TO1, TNLEAVES, rt);

    /* determinism: rebuild from the same leaves, same rt/digests */
    alloc_witness(wt2, nvec, lens);
    for(i=0;i<TNLEAVES;i++){
      polyvec_copy(wt2->s[i], wt->s[i], 1, 1, TKG);
    }
    polxvec_init(rt2, DAS_HASH_RANK, 1);
    das_tree_build(wt2, TKG, TO0, TO1, TNLEAVES, rt2);
    {
      polxvec diff;
      int same = 1;
      size_t p;

      polxvec_init(diff, DAS_HASH_RANK, 0);
      polxvec_sub(diff, rt, rt2);
      if(!polxvec_iszero(diff)) same = 0;
      polxvec_free(diff);

      for(i=TNLEAVES;i<nvec;i++){
        for(p=0;p<DAS_HASH_DIG;p++){
          if(memcmp(wt->s[i][p]->c, wt2->s[i][p]->c, N*sizeof(int16_t)) != 0) same = 0;
        }
      }
      check("das_tree_build is deterministic (same leaves -> same digests/rt)", same);
    }
    witness_free(wt2);
    polxvec_free(rt2);

    /* every leaf's path verifies */
    {
      int allok = 1;
      poly *path = _aligned_alloc(64, test_nlevels(TNLEAVES)*DAS_HASH_DIG*sizeof(poly));
      for(leaf_idx=0; leaf_idx<TNLEAVES; leaf_idx++){
        das_tree_path(wt, TNLEAVES, leaf_idx, path);
        if(!das_tree_verify_path(wt->s[leaf_idx], TKG, TO0, TO1, TNLEAVES, leaf_idx, path, rt)){
          allok = 0;
        }
      }
      check("every leaf's path verifies against rt", allok);
      free(path);
    }

    /* tampered sibling is rejected */
    {
      poly *path = _aligned_alloc(64, test_nlevels(TNLEAVES)*DAS_HASH_DIG*sizeof(poly));
      das_tree_path(wt, TNLEAVES, 0, path);
      path[0]->c[0] += 1; /* corrupt one coefficient of the sibling digest */
      check("a tampered sibling digest is rejected",
            !das_tree_verify_path(wt->s[0], TKG, TO0, TO1, TNLEAVES, 0, path, rt));
      free(path);
    }

    /* tampered leaf is rejected */
    {
      poly *path = _aligned_alloc(64, test_nlevels(TNLEAVES)*DAS_HASH_DIG*sizeof(poly));
      poly tampered[TKG];
      das_tree_path(wt, TNLEAVES, 1, path);
      polyvec_copy(tampered, wt->s[1], 1, 1, TKG);
      tampered[0]->c[0] += 1;
      check("a tampered leaf is rejected",
            !das_tree_verify_path(tampered, TKG, TO0, TO1, TNLEAVES, 1, path, rt));
      free(path);
    }

    /* das_tree_path_is_short: honest paths pass, and the digit range is
       exactly [-512, 512). Tested on the predicate directly - an
       out-of-range digit fed to das_tree_verify_path also changes the
       hash, so a path-level test would pass with or without the range
       check and couldn't tell whether it is there. */
    {
      size_t nlevels = test_nlevels(TNLEAVES);
      size_t ndig = nlevels*DAS_HASH_DIG;
      poly *path = _aligned_alloc(64, ndig*sizeof(poly));
      int allshort = 1;

      for(leaf_idx=0; leaf_idx<TNLEAVES; leaf_idx++){
        das_tree_path(wt, TNLEAVES, leaf_idx, path);
        if(!das_tree_path_is_short(path, ndig)) allshort = 0;
      }
      check("every honest path passes das_tree_path_is_short", allshort);

      das_tree_path(wt, TNLEAVES, 0, path);
      path[ndig-1]->c[N-1] = 511;
      check("das_tree_path_is_short accepts digit 511", das_tree_path_is_short(path, ndig));
      path[ndig-1]->c[N-1] = -512;
      check("das_tree_path_is_short accepts digit -512", das_tree_path_is_short(path, ndig));
      path[ndig-1]->c[N-1] = 512;
      check("das_tree_path_is_short rejects digit 512", !das_tree_path_is_short(path, ndig));
      path[ndig-1]->c[N-1] = -513;
      check("das_tree_path_is_short rejects digit -513", !das_tree_path_is_short(path, ndig));
      free(path);
    }

    /* one hash cross-checked against a direct computation */
    {
      polxvec a0_sv, w_sv, u_direct, recon;
      polxvec_init_subvec2(a0_sv, das_key, TO0, 1, das_key->len - TO0);
      polxvec_init(w_sv, TKG, 0);
      polxvec_frompolyvec(w_sv, wt->s[0], 1, TKG, 1);
      polxvec_init(u_direct, DAS_HASH_RANK, 0);
      polxvec_sprod_extension(u_direct, a0_sv, w_sv);

      polxvec_init(recon, DAS_HASH_RANK, 0);
      polxvec_reconstruct(recon, wt->s[TNLEAVES], DAS_HASH_RANK, DAS_HASH_DCOUNT, DAS_HASH_DBASE);

      polxvec_sub(recon, recon, u_direct);
      check("leaf 0's digest matches a direct A_0 product recompute",
            polxvec_iszero(recon));

      polxvec_free(w_sv);
      polxvec_free(u_direct);
      polxvec_free(recon);
    }

    /* hash constraints: verify() on honest tree, and after tampering */
    {
      statement st;
      statement_init(st, nvec, nvec);
      for(i=0;i<TNLEAVES;i++){
        st->n[i] = TKG;
        st->normsq[i] = (uint64_t) TKG*N*(TB/2)*(TB/2);
        st->normty[i] = L2EXACT;
      }
      for(i=TNLEAVES;i<nvec;i++){
        st->n[i] = DAS_HASH_DIG;
        st->normsq[i] = 12ULL*256*512*512;
        st->normty[i] = L2EXACT;
      }
      rqcnstset_init(st->rqcnst, 0, 2*TNLEAVES-1);
      st->rqcnst->ncom = 0;
      zqcnstset_init(st->zqcnst, 0, 0, 0, 0, 0);
      memset(st->h, 0, 16);
      das_append_hash_cnst(st, TKG, TO0, TO1, TNLEAVES, rt);

      check("honest tree verifies against its hash constraints (smpl_verify)",
            verify(st, wt));

      wt->s[TNLEAVES][0]->c[0] += 1;
      check("a tampered digest is rejected by the hash constraints",
            !verify(st, wt));
      wt->s[TNLEAVES][0]->c[0] -= 1;

      wt->s[0][0]->c[0] += 1;
      check("a tampered leaf is rejected by the hash constraints",
            !verify(st, wt));
      wt->s[0][0]->c[0] -= 1;

      statement_free(st);
    }

    polxvec_free(rt);
    witness_free(wt);
  }

  /* ---- Part B: full proof, real RS codeword, ordered Fiat-Shamir ---- */
  {
    const uint64_t Q = PS_Q;
    uint64_t *C;
    witness wt;
    statement ist, vst;
    polxvec rt;
    polx rho, gam;
    uint64_t state;
    size_t r, j;

    C = _malloc(TROWS*TNLEAVES*sizeof(uint64_t));
    state = 99;
    for(r=0;r<TROWS;r++){
      uint64_t coeff[TM];
      size_t c;
      for(c=0;c<TM;c++) coeff[c] = splitmix64(&state) % Q;
      for(j=0;j<TNLEAVES;j++){
        uint64_t acc = 0, jp = 1;
        for(c=0;c<TM;c++){
          acc = s_addmod(acc, s_mulmod(coeff[c], jp, Q), Q);
          jp = s_mulmod(jp, j, Q);
        }
        C[r*TNLEAVES+j] = acc;
      }
    }

    alloc_witness(wt, nvec, lens);
    das_load_leaves(wt, C, TNLEAVES, TNLEAVES, TB, TK, TG);

    polxvec_init(rt, DAS_HASH_RANK, 1);
    das_tree_build(wt, TKG, TO0, TO1, TNLEAVES, rt);

    statement_init(ist, nvec, nvec);
    for(i=0;i<TNLEAVES;i++){
      ist->n[i] = TKG;
      ist->normsq[i] = (uint64_t) TKG*N*(TB/2)*(TB/2);
      ist->normsq_req[i] = 304204627573060ULL;
      ist->normty[i] = L2APPROX;
    }
    for(i=TNLEAVES;i<nvec;i++){
      ist->n[i] = DAS_HASH_DIG;
      ist->normsq[i] = 12ULL*256*512*512;
      ist->normsq_req[i] = 153244308584425ULL;
      ist->normty[i] = L2APPROX;
    }
    rqcnstset_init(ist->rqcnst, 1, 2*TNLEAVES-1);
    ist->rqcnst->nsparse = 0;
    ist->rqcnst->ncom = 0;
    zqcnstset_init(ist->zqcnst, 0, 0, 0, 0, 0);
    memset(ist->h, 0, 16);

    /* Fiat-Shamir order: tree -> rt (via hash constraints) -> rho, gamma -> parity */
    das_append_hash_cnst(ist, TKG, TO0, TO1, TNLEAVES, rt);
    das_derive_challenges(rho, gam, ist->h);
    check("das_append_parity succeeds on the prover statement",
          das_append_parity(ist, TNLEAVES, TG, TM, TB, TK, rho, gam) == 0);
    {
      /* the parity constraint's derived leaf offsets must be the hash
         constraints' leaf offsets */
      int same = 1;
      for(i=0;i<TNLEAVES;i++){
        if(ist->rqcnst->sparse[0]->lin->off[i] != ist->rqcnst->com[i]->comw_off[0]) same = 0;
      }
      check("parity leaf offsets equal the leaf hash constraints' offsets", same);
    }

    check("real RS codeword + tree verifies end to end (verify)", verify(ist, wt));

    /* verifier statement: same public data, no witness at all */
    statement_init(vst, nvec, nvec);
    for(i=0;i<nvec;i++){
      vst->n[i] = ist->n[i];
      vst->normsq[i] = ist->normsq[i];
      vst->normsq_req[i] = ist->normsq_req[i];
      vst->normty[i] = ist->normty[i];
    }
    rqcnstset_init(vst->rqcnst, 1, 2*TNLEAVES-1);
    vst->rqcnst->nsparse = 0;
    vst->rqcnst->ncom = 0;
    zqcnstset_init(vst->zqcnst, 0, 0, 0, 0, 0);
    memset(vst->h, 0, 16);
    das_append_hash_cnst(vst, TKG, TO0, TO1, TNLEAVES, rt);
    {
      polx rho_v, gam_v;
      das_derive_challenges(rho_v, gam_v, vst->h);
      check("das_append_parity succeeds on the verifier statement",
            das_append_parity(vst, TNLEAVES, TG, TM, TB, TK, rho_v, gam_v) == 0);
    }
    check("a witness-free verifier statement reproduces the same st->h",
          memcmp(ist->h, vst->h, 16) == 0);

    {
      dch_pack_params pp;
      dch_pack_proof pi;
      size_t pibits;
      int ok;

      ok = !dch_pack_params_gen(pp, &pibits, ist, 0);
      check("dch_pack_params_gen finds parameters", ok);
      if(ok){
        dch_pack_prove(pi, ist, wt, pp);
        check("dch_pack_verify accepts the honest proof against the "
              "witness-free verifier statement", dch_pack_verify(vst, pp, pi));
        dch_pack_proof_free(pi);
        dch_pack_params_free(pp);
      }
    }

    statement_free(ist);
    statement_free(vst);
    witness_free(wt);
    polxvec_free(rt);
    free(C);
  }

  das_key_free();
  comkey_free();

  if(nfail){
    printf("\n%d check(s) FAILED\n", nfail);
    return 1;
  }
  printf("\nall checks PASSED\n");
  return 0;
}
