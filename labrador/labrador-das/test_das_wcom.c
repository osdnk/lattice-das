/*
  Test for the DAS leaf commitment (das_wcom_build/das_append_wcom_cnst)
  and the separate tree key (das_key).

  Pipeline, in Fiat-Shamir order:
    leaves -> tree (das_key) -> rt -> hash constraints
           -> leaf commitment u (comkey) -> wcom constraints
           -> rho, gamma from st->h -> parity constraint

  Checks:
    1. the honest witness satisfies the whole statement (verify) and is
       accepted by dch_pack_prove/verify against a witness-free verifier
       statement built from (rt, u) only, with the same st->h;
    2. u changes st->h, and with it rho and gamma;
    3. a leaf changed after das_wcom_build fails the wcom constraints, even
       with the tree rebuilt so the tree constraints hold (verify);
    4. one t^ digit changed fails the wcom constraints (verify);
    5. the honest proof is rejected against a statement with a different u;
    6. key separation: the tree's matrices are not comkey's - a tree built
       from comkey gives a different root, and a tree constraint pointed back
       at comkey (key = NULL) is not satisfied by the honest witness.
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
#define TM (TNLEAVES/2)
#define TROWS (TG*N)
#define TO1 0             /* das_key offsets of the tree matrices */
#define TO0 24
#define TOW 0             /* comkey offsets of the leaf commitment */
#define TOB 0
#define TNVEC (4*TNLEAVES-2)
#define TNCOM (3*TNLEAVES)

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

/* a (TG*N) x TNLEAVES table whose rows are RS[TNLEAVES, TM] codewords */
static uint64_t *rs_table(uint64_t seed){
  uint64_t *C = _malloc(TROWS*TNLEAVES*sizeof(uint64_t));
  size_t r, j, c;
  const uint64_t Q = PS_Q;

  for(r=0;r<TROWS;r++){
    uint64_t coeff[TM];
    for(c=0;c<TM;c++) coeff[c] = splitmix64(&seed) % Q;
    for(j=0;j<TNLEAVES;j++){
      uint64_t acc = 0, jp = 1;
      for(c=0;c<TM;c++){
        acc = s_addmod(acc, s_mulmod(coeff[c], jp, Q), Q);
        jp = s_mulmod(jp, j, Q);
      }
      C[r*TNLEAVES+j] = acc;
    }
  }
  return C;
}

static void alloc_witness(witness wt){
  size_t i, nn = 0;
  witness_init(wt, TNVEC, TNVEC);
  for(i=0;i<TNVEC;i++){
    wt->n[i] = (i < TNLEAVES) ? TKG : DAS_HASH_DIG;
    nn += wt->n[i];
  }
  wt->s[0] = _aligned_alloc(64, nn*sizeof(poly));
  memset(wt->s[0], 0, nn*sizeof(poly));
  for(i=1;i<TNVEC;i++) wt->s[i] = &wt->s[i-1][wt->n[i-1]];
}

/* shapes and norms, empty constraint sets */
static void init_statement(statement st){
  size_t i;
  statement_init(st, TNVEC, TNVEC);
  for(i=0;i<TNVEC;i++){
    if(i < TNLEAVES){
      st->n[i] = TKG;
      st->normsq[i] = (uint64_t) TKG*N*(TB/2)*(TB/2);
      st->normsq_req[i] = 304204627573060ULL;
    }
    else{
      st->n[i] = DAS_HASH_DIG;
      st->normsq[i] = 12ULL*256*512*512;
      st->normsq_req[i] = 153244308584425ULL;
    }
    st->normty[i] = L2APPROX;
  }
  rqcnstset_init(st->rqcnst, 1, TNCOM);
  st->rqcnst->nsparse = 0;
  st->rqcnst->ncom = 0;
  zqcnstset_init(st->zqcnst, 0, 0, 0, 0, 0);
  memset(st->h, 0, 16);
}

/* every constraint from public data (rt, u), in Fiat-Shamir order;
   returns das_append_parity's result */
static int build_statement(statement st, const polxvec rt, const polxvec u){
  polx rho, gam;
  init_statement(st);
  das_append_hash_cnst(st, TKG, TO0, TO1, TNLEAVES, rt);
  das_append_wcom_cnst(st, TKG, TOW, TOB, TNLEAVES, u);
  das_derive_challenges(rho, gam, st->h);
  return das_append_parity(st, TNLEAVES, TG, TM, TB, TK, rho, gam);
}

/* checks only the comcnsts [from, to) of st against wt */
static int com_range_ok(const statement st, const witness wt, size_t from, size_t to){
  size_t i, nn = 0;
  int ok = 1;
  polxvec sxl;

  for(i=0;i<wt->r;i++) nn += wt->n[i];
  polxvec_init(sxl, nn, 1);
  polxvec_frompolyvec(sxl, wt->s[0], 1, nn, 1);
  for(i=from;i<to;i++){
    if(!comcnst_check(st->rqcnst->com[i], sxl)) ok = 0;
  }
  polxvec_free(sxl);
  return ok;
}

int main(void){
  uint64_t *C;
  witness wt;
  statement ist, vst;
  polxvec rt, u;
  size_t i, nn;
  /* comcnst ranges: tree [0, 2n-1), leaf commitment [2n-1, 3n) */
  const size_t tree_end = 2*TNLEAVES-1, wcom_end = TNCOM;

  das_key_init(TO0+TKG > TO1+2*DAS_HASH_DIG ? TO0+TKG : TO1+2*DAS_HASH_DIG);
  comkey_init(TKG > TNLEAVES*DAS_HASH_DIG ? TKG : TNLEAVES*DAS_HASH_DIG);

  C = rs_table(7);
  alloc_witness(wt);
  das_load_leaves(wt, C, TNLEAVES, TNLEAVES, TB, TK, TG);
  polxvec_init(rt, DAS_HASH_RANK, 1);
  polxvec_init(u, DAS_WCOM_RANK, 1);
  das_tree_build(wt, TKG, TO0, TO1, TNLEAVES, rt);
  das_wcom_build(wt, TKG, TOW, TOB, TNLEAVES, u);

  /* ---- 1: honest ---- */
  check("honest: prover statement builds", build_statement(ist, rt, u) == 0);
  check("honest: comcnst count is 3n", ist->rqcnst->ncom == TNCOM);
  check("honest: the witness satisfies tree + wcom + parity (verify)", verify(ist, wt));
  check("honest: verifier statement from (rt, u) builds", build_statement(vst, rt, u) == 0);
  check("honest: same st->h on both sides", memcmp(ist->h, vst->h, 16) == 0);
  {
    dch_pack_params pp;
    dch_pack_proof pi;
    size_t pibits;
    int ok = !dch_pack_params_gen(pp, &pibits, ist, 0);

    check("honest: dch_pack_params_gen finds parameters", ok);
    if(ok){
      dch_pack_prove(pi, ist, wt, pp);
      check("honest: dch_pack_verify accepts against the verifier statement",
            dch_pack_verify(vst, pp, pi));

      /* ---- 5: a different u, same proof ---- */
      {
        statement st5;
        polxvec u5;
        polxvec_init(u5, DAS_WCOM_RANK, 1);
        polxvec_copy(u5, u);
        polxvec_scale(u5, u5, 2);
        polxvec_refresh(u5);
        build_statement(st5, rt, u5);
        check("5: a different u gives a different st->h", memcmp(st5->h, ist->h, 16) != 0);
        check("5: the honest proof is rejected against a different u",
              !dch_pack_verify(st5, pp, pi));
        statement_free(st5);
        polxvec_free(u5);
      }
      dch_pack_proof_free(pi);
      dch_pack_params_free(pp);
    }
  }

  /* ---- 2: u feeds rho, gamma ---- */
  {
    statement s_nowcom;
    polx r1, g1, r2, g2;
    init_statement(s_nowcom);
    das_append_hash_cnst(s_nowcom, TKG, TO0, TO1, TNLEAVES, rt);
    das_derive_challenges(r1, g1, s_nowcom->h);
    das_append_wcom_cnst(s_nowcom, TKG, TOW, TOB, TNLEAVES, u);
    das_derive_challenges(r2, g2, s_nowcom->h);
    {
      polx d;
      polx_sub(d, r1, r2);
      check("2: rho differs once u is absorbed", !polx_iszero(d));
    }
    statement_free(s_nowcom);
  }

  nn = 0;
  for(i=0;i<wt->r;i++) nn += wt->n[i];

  /* ---- 3: leaf changed after commitment, tree rebuilt ---- */
  {
    witness w3;
    polxvec rt3;
    statement st3;
    alloc_witness(w3);
    polyvec_copy(w3->s[0], wt->s[0], 1, 1, nn);
    w3->s[3][0]->c[5] += 1;          /* leaf 3 changed after das_wcom_build */
    polxvec_init(rt3, DAS_HASH_RANK, 1);
    das_tree_build(w3, TKG, TO0, TO1, TNLEAVES, rt3); /* tree consistent again */
    build_statement(st3, rt3, u);
    check("3: the rebuilt tree constraints hold", com_range_ok(st3, w3, 0, tree_end));
    check("3: the wcom constraints fail for the changed leaf",
          !com_range_ok(st3, w3, tree_end, wcom_end));
    check("3: verify rejects", !verify(st3, w3));
    statement_free(st3);
    polxvec_free(rt3);
    witness_free(w3);
  }

  /* ---- 4: one t^ digit changed ---- */
  {
    witness w4;
    alloc_witness(w4);
    polyvec_copy(w4->s[0], wt->s[0], 1, 1, nn);
    w4->s[DAS_WCOM_IDX(TNLEAVES) + 2][7]->c[11] += 1;
    check("4: the wcom constraints fail for a changed t^ digit",
          !com_range_ok(ist, w4, tree_end, wcom_end));
    check("4: the tree constraints still hold", com_range_ok(ist, w4, 0, tree_end));
    witness_free(w4);
  }

  /* ---- 6: key separation ---- */
  {
    witness w6;
    polxvec rt6, a0c, w_sv, t_dk, t_ck;
    alloc_witness(w6);
    polyvec_copy(w6->s[0], wt->s[0], 1, 1, nn);

    /* A0 from das_key vs from comkey on the same leaf */
    polxvec_init(w_sv, TKG, 1);
    polxvec_frompolyvec(w_sv, wt->s[0], 1, TKG, 1);
    polxvec_init(t_dk, DAS_HASH_RANK, 1);
    polxvec_init(t_ck, DAS_HASH_RANK, 1);
    polxvec_init_subvec2(a0c, das_key, TO0, 1, das_key->len - TO0);
    polxvec_sprod_extension(t_dk, a0c, w_sv);
    comkey_init(TO0+TKG);
    polxvec_init_subvec2(a0c, comkey, TO0, 1, comkey->len - TO0);
    polxvec_sprod_extension(t_ck, a0c, w_sv);
    polxvec_sub(t_ck, t_ck, t_dk);
    check("6: the tree's A0 (das_key) differs from comkey at the same offset",
          !polxvec_iszero(t_ck));

    /* the tree constraints are tagged with das_key ... */
    {
      int all = 1;
      for(i=0;i<tree_end;i++) if(ist->rqcnst->com[i]->key != das_key) all = 0;
      for(i=tree_end;i<wcom_end;i++) if(ist->rqcnst->com[i]->key != NULL) all = 0;
      check("6: tree constraints use das_key, wcom constraints use comkey", all);
    }
    /* ... and evaluated against comkey instead, they fail */
    {
      const struct polxvec_str *saved = ist->rqcnst->com[0]->key;
      ist->rqcnst->com[0]->key = NULL;
      check("6: a leaf-hash constraint pointed at comkey is not satisfied",
            !com_range_ok(ist, wt, 0, 1));
      ist->rqcnst->com[0]->key = saved;
      check("6: restored, it is satisfied again", com_range_ok(ist, wt, 0, 1));
    }
    polxvec_init(rt6, DAS_HASH_RANK, 1);
    das_tree_build(w6, TKG, TO0, TO1, TNLEAVES, rt6);
    polxvec_sub(rt6, rt6, rt);
    check("6: das_tree_build is deterministic on das_key", polxvec_iszero(rt6));

    polxvec_free(rt6);
    polxvec_free(w_sv);
    polxvec_free(t_dk);
    polxvec_free(t_ck);
    witness_free(w6);
  }

  statement_free(ist);
  statement_free(vst);
  witness_free(wt);
  polxvec_free(rt);
  polxvec_free(u);
  free(C);
  das_key_free();
  comkey_free();

  if(nfail){
    printf("\n%d check(s) FAILED\n", nfail);
    return 1;
  }
  printf("\nall checks PASSED\n");
  return 0;
}
