/*
  Tamper tests for the DAS argument. Builds one small honest pipeline
  (das_setup.h, the same code bench_das.c runs at full scale), checks it
  is accepted, both against the prover's statement and against a
  verifier statement rebuilt from public data, then checks that each of
  these is rejected:

    1. a tampered leaf witness (hash constraints)
    2. a verifier statement for a different Merkle root
    3. a non-codeword table (parity constraint), corrupted in the first
       ring row (3) or the last (3b)
    4. a verifier statement with different rho and gamma (4), or with
       gamma off by one bit (4b)
    5. a tampered sibling digest on a Merkle path
    6. a sibling digit outside [-512, 512) (das_tree_path_is_short)
    7. a leaf corrupted after the tree was built, opened by the client
    8. the leaves replaced by another valid codeword after the leaf
       commitment u, with the tree rebuilt so the root is consistent
       (leaf-commitment constraints) (8); a
       witness swapped for another valid codeword after rho and gamma were
       fixed, with rt and u recomputed but the old challenges kept (8b); the
       honest proof against a different u (8c)

  2, 4, 4b, 8b and 8c change the statement, and with it st->h, so they show
  the proof is bound to its statement rather than which constraint catches
  it.

  Exit code is the number of unexpected results.
*/
#include <stdio.h>
#include <stdint.h>
#include <string.h>

#include "das_setup.h"
#include "polz.h"

static int nfail = 0;

static void check(const char *what, int expect_pass, int got_pass){
  int ok = (expect_pass == got_pass);
  printf("%s: %s (expected %s, got %s)\n", ok ? "PASS" : "FAIL", what,
         expect_pass ? "accept" : "reject", got_pass ? "accept" : "reject");
  if(!ok) nfail++;
  fflush(stdout);
}

/* Proves a table with entry (row, col) incremented; the proof must be rejected. */
static void check_corrupt_codeword(const das_setup_cfg *cfg, size_t row, size_t col,
                                   const char *what_build, const char *what_reject)
{
  size_t n_leaves = cfg->n_leaves, g = cfg->g;
  uint64_t *C2;
  witness wt2;
  statement ist2;
  polxvec rt2, u2;
  dch_pack_params pp2;
  dch_pack_proof pi2;
  size_t pibits2;
  int parity_ok2, params_ok2;

  C2 = das_setup_encode(n_leaves, g, 2);
  if(!C2){
    fprintf(stderr, "das_encode_table failed for %s\n", what_build);
    nfail++;
    return;
  }
  C2[row*n_leaves + col] = (C2[row*n_leaves + col] + 1) % PS_Q; /* breaks the RS dual-code equation of that field row */

  das_setup_alloc(n_leaves, g, wt2);
  das_setup_init_statement(ist2, n_leaves, g);
  polxvec_init(rt2, DAS_HASH_RANK, 1);
  polxvec_init(u2, DAS_WCOM_RANK, 1);

  parity_ok2 = das_setup_build_honest(cfg, C2, wt2, ist2, rt2, u2) == 0;
  params_ok2 = parity_ok2 && !dch_pack_params_gen(pp2, &pibits2, ist2, 0);
  check(what_build, 1, params_ok2);
  if(params_ok2){
    dch_pack_prove(pi2, ist2, wt2, pp2);
    check(what_reject, 0, dch_pack_verify(ist2, pp2, pi2));
    dch_pack_proof_free(pi2);
    dch_pack_params_free(pp2);
  }
  statement_free(ist2);
  witness_free(wt2);
  polxvec_free(rt2);
  polxvec_free(u2);
  free(C2);
}

/* The statement for (rt, u) with the given challenges instead of the
   ones its transcript derives. Returns das_append_parity's result. */
static int stmt_with_challenges(statement st, const das_setup_cfg *cfg,
                                const polxvec rt, const polxvec u,
                                const polx rho, const polx gamma)
{
  size_t n_leaves = cfg->n_leaves, g = cfg->g;

  das_setup_init_statement(st, n_leaves, g);
  das_setup_append_commitments(st, cfg, rt, u);
  return das_append_parity(st, n_leaves, g, n_leaves/2, DAS_SETUP_DB, DAS_SETUP_DK,
                           rho, gamma);
}

/* Whether two polxvecs of length len are equal. */
static int polxvec_equal(const polxvec a, const polxvec b, size_t len){
  polxvec d;
  int z;

  polxvec_init(d, len, 1);
  polxvec_sub(d, a, b);
  z = polxvec_iszero(d);
  polxvec_free(d);
  return z;
}

/* The challenges the transcript for (rt, u) derives. */
static void honest_challenges(polx rho, polx gamma, const das_setup_cfg *cfg,
                              const polxvec rt, const polxvec u)
{
  statement t;

  das_setup_init_statement(t, cfg->n_leaves, cfg->g);
  das_setup_append_commitments(t, cfg, rt, u);
  das_derive_challenges(rho, gamma, t->h);
  statement_free(t);
}

/* Whether pi verifies against a statement for (rt, u) with the given challenges. */
static int verify_with_challenges(const das_setup_cfg *cfg, const polxvec rt,
                                  const polxvec u,
                                  const polx rho, const polx gamma,
                                  const dch_pack_params pp, const dch_pack_proof pi)
{
  statement vst;
  int ok;

  ok = stmt_with_challenges(vst, cfg, rt, u, rho, gamma) == 0;
  ok = ok && dch_pack_verify(vst, pp, pi);
  statement_free(vst);
  return ok;
}

/* 4 levels, kg=16, (4*256) x 16 table: runs in well under a second */
static const das_setup_cfg CFG = { /* n_leaves */ 16, /* g */ 4 };

int main(void){
  das_setup_cfg cfg = CFG;
  size_t n_leaves = cfg.n_leaves, g = cfg.g;
  size_t kg = DAS_SETUP_DK*g;
  uint64_t *C;
  witness wt;
  statement ist;
  polxvec rt, u;
  dch_pack_params pp;
  dch_pack_proof pi;
  size_t pibits;
  int parity_ok, params_ok;

  das_init();
  das_setup_init_keys(g, n_leaves);

  /* ---- honest pipeline, reused by most scenarios ---- */
  C = das_setup_encode(n_leaves, g, 1);
  if(!C){
    fprintf(stderr, "das_encode_table failed - cannot run check_das\n");
    return 1;
  }

  das_setup_alloc(n_leaves, g, wt);
  das_setup_init_statement(ist, n_leaves, g);
  polxvec_init(rt, DAS_HASH_RANK, 1);
  polxvec_init(u, DAS_WCOM_RANK, 1);

  parity_ok = das_setup_build_honest(&cfg, C, wt, ist, rt, u);
  check("honest pipeline: das_append_parity succeeds", 1, parity_ok == 0);

  params_ok = !dch_pack_params_gen(pp, &pibits, ist, 0);
  check("honest pipeline: dch_pack_params_gen finds parameters", 1, params_ok);
  if(!params_ok){
    fprintf(stderr, "params_gen failed on the honest statement - cannot "
                     "run the rest of check_das\n");
    return 1 + nfail;
  }

  dch_pack_prove(pi, ist, wt, pp);

  /* ---- control: the honest proof must be accepted ---- */
  check("control: honest proof against the prover's statement",
        1, dch_pack_verify(ist, pp, pi));

  /* ---- control: and against the verifier's own statement and params ---- */
  {
    statement vst;
    dch_pack_params pp_v;
    size_t pibits_v = 0;
    int vparity_ok, vparams_ok;

    vparity_ok = das_setup_build_verifier_stmt(vst, &cfg, rt, u) == 0;
    check("control: witness-free verifier statement reproduces st->h",
          1, vparity_ok && memcmp(vst->h, ist->h, 16) == 0);
    vparams_ok = vparity_ok && !dch_pack_params_gen(pp_v, &pibits_v, vst, 0);
    check("control: verifier-derived params match the prover's in size",
          1, vparams_ok && pibits_v == pibits);
    check("control: honest proof against the witness-free statement and "
          "verifier-derived params", 1, vparams_ok && dch_pack_verify(vst, pp_v, pi));
    if(vparams_ok) dch_pack_params_free(pp_v);
    statement_free(vst);
  }

  /* ---- 1: a tampered leaf witness given to the prover ---- */
  {
    witness wt_bad;
    dch_pack_proof pi_bad;

    witness_copy(wt_bad, wt);
    wt_bad->s[0][0]->c[0] += 1; /* one coefficient of leaf 0's first digit */

    dch_pack_prove(pi_bad, ist, wt_bad, pp);
    check("1: a tampered leaf witness is rejected",
          0, dch_pack_verify(ist, pp, pi_bad));

    dch_pack_proof_free(pi_bad);
    witness_free(wt_bad);
  }

  /* ---- 2: verifier statement built against the wrong root ---- */
  {
    statement vst;
    polxvec rt_wrong, one;
    int vparity_ok;

    polxvec_init(one, DAS_HASH_RANK, 1);
    polxvec_setzero(one, 0, 1, DAS_HASH_RANK);
    polxvec_monomial(one, 0, 0, 1); /* one = (1, 0, 0) */
    polxvec_init(rt_wrong, DAS_HASH_RANK, 1);
    polxvec_add(rt_wrong, rt, one); /* rt_wrong != rt */

    vparity_ok = das_setup_build_verifier_stmt(vst, &cfg, rt_wrong, u) == 0;
    check("2: the proof is rejected against a statement for a different root",
          0, vparity_ok && dch_pack_verify(vst, pp, pi));

    statement_free(vst);
    polxvec_free(rt_wrong);
    polxvec_free(one);
  }

  /* ---- 3/3b: a non-codeword table with an honest tree, so only the
     parity constraint can catch it ---- */
  check_corrupt_codeword(&cfg, 0, 0,
    "3: a corrupted (non-codeword) C still builds a statement/params",
    "3: a corrupted (non-codeword) C is rejected by the parity constraint");
  check_corrupt_codeword(&cfg, (g-1)*N + (N-1), n_leaves/2 + 1,
    "3b: C corrupted in the last ring row still builds a statement/params",
    "3b: C corrupted in ring row g-1, coefficient N-1, is rejected by the "
    "parity constraint");

  /* ---- 4/4b: verifier statements with other parity challenges ---- */
  {
    statement vst;
    polx rho_v, gam_v, rho_h, gam_h;

    /* 4: both challenges from a one-bit-flipped transcript hash */
    das_setup_init_statement(vst, n_leaves, g);
    das_setup_append_commitments(vst, &cfg, rt, u);
    {
      uint8_t h_tampered[16];
      memcpy(h_tampered, vst->h, 16);
      h_tampered[0] ^= 0x01;
      das_derive_challenges(rho_v, gam_v, h_tampered);
      das_derive_challenges(rho_h, gam_h, vst->h); /* the honest pair, for 4b */
    }
    statement_free(vst);
    check("4: the proof is rejected against a statement with a different rho "
          "and gamma", 0, verify_with_challenges(&cfg, rt, u, rho_v, gam_v, pp, pi));

    /* 4b: the honest rho, gamma with coefficient 0 flipped */
    {
      polx flip, gam_f;
      polz z;
      zz c0;
      int64_t g0;

      polz_frompolx(z, gam_h);
      polz_center(z);
      polz_getcoeff(c0, z, 0);
      g0 = int64_fromzz(c0);
      polx_monomial(flip, 0, g0 ? -1 : 1);
      polx_add(gam_f, gam_h, flip);
      check("4b: control - the honest rho and gamma accept", 1,
            verify_with_challenges(&cfg, rt, u, rho_h, gam_h, pp, pi));
      check("4b: the proof is rejected with the same rho and a gamma one bit off",
            0, verify_with_challenges(&cfg, rt, u, rho_h, gam_f, pp, pi));
    }
  }

  /* ---- 8: the leaves replaced after u was computed. The new leaves are
     another valid codeword (so the parity constraint holds for any
     challenges) and the tree is rebuilt (so every tree constraint holds),
     but the old t^ and u are kept, so only the leaf-commitment inner
     constraints can catch it. The control recomputes t^ and u for the
     same leaves and must be accepted. ---- */
  {
    uint64_t *C8;
    witness w8;
    statement st8;
    polxvec rt8, u8;
    dch_pack_proof pi8;

    C8 = das_setup_encode(n_leaves, g, 4);
    witness_copy(w8, wt); /* keeps the old t^ */
    das_load_leaves(w8, C8, n_leaves, n_leaves, DAS_SETUP_DB, DAS_SETUP_DK, g);
    polxvec_init(rt8, DAS_HASH_RANK, 1);
    das_tree_build(w8, kg, DAS_SETUP_O0, DAS_SETUP_O1, n_leaves, rt8);

    check("8: the rebuilt tree has a different root", 0,
          polxvec_equal(rt8, rt, DAS_HASH_RANK));
    check("8: the statement for the rebuilt root and the old u builds", 1,
          das_setup_build_verifier_stmt(st8, &cfg, rt8, u) == 0);
    dch_pack_prove(pi8, st8, w8, pp);
    check("8: leaves replaced after the leaf commitment are rejected",
          0, dch_pack_verify(st8, pp, pi8));
    dch_pack_proof_free(pi8);
    statement_free(st8);

    /* control: the same leaves and tree with t^ and u recomputed */
    polxvec_init(u8, DAS_WCOM_RANK, 1);
    das_wcom_build(w8, kg, DAS_SETUP_OW, DAS_SETUP_OB, n_leaves, u8);
    {
      int ok8 = das_setup_build_verifier_stmt(st8, &cfg, rt8, u8) == 0;
      if(ok8){
        dch_pack_prove(pi8, st8, w8, pp);
        ok8 = dch_pack_verify(st8, pp, pi8);
        dch_pack_proof_free(pi8);
      }
      check("8: control - the same leaves with a recomputed u are accepted", 1, ok8);
    }
    statement_free(st8);

    polxvec_free(rt8);
    polxvec_free(u8);
    witness_free(w8);
    free(C8);
  }

  /* ---- 8b: after rho, gamma are fixed by (rt, u), the prover swaps in
     another valid codeword and recomputes the tree and the leaf
     commitment, but keeps the old challenges. A codeword satisfies the
     parity check for every challenge, so the proof is valid for the
     prover's statement; only the transcript can reject it. ---- */
  {
    uint64_t *Cb;
    witness wb;
    statement stb_p, stb_v;
    polxvec rtb, ub;
    polx rho_h, gam_h;
    dch_pack_proof pib;
    int ok;

    honest_challenges(rho_h, gam_h, &cfg, rt, u);

    Cb = das_setup_encode(n_leaves, g, 3);
    das_setup_alloc(n_leaves, g, wb);
    polxvec_init(rtb, DAS_HASH_RANK, 1);
    polxvec_init(ub, DAS_WCOM_RANK, 1);
    das_load_leaves(wb, Cb, n_leaves, n_leaves, DAS_SETUP_DB, DAS_SETUP_DK, g);
    das_tree_build(wb, kg, DAS_SETUP_O0, DAS_SETUP_O1, n_leaves, rtb);
    das_wcom_build(wb, kg, DAS_SETUP_OW, DAS_SETUP_OB, n_leaves, ub);

    ok = stmt_with_challenges(stb_p, &cfg, rtb, ub, rho_h, gam_h) == 0;
    check("8b: the swapped witness satisfies the statement with the old "
          "challenges (verify)", 1, ok && verify(stb_p, wb));
    if(ok){
      dch_pack_prove(pib, stb_p, wb, pp);
      check("8b: control - the proof verifies against the prover's statement",
            1, dch_pack_verify(stb_p, pp, pib));
      ok = das_setup_build_verifier_stmt(stb_v, &cfg, rtb, ub) == 0;
      {
        polx rho_b, gam_b, d;
        honest_challenges(rho_b, gam_b, &cfg, rtb, ub);
        polx_sub(d, rho_b, rho_h);
        check("8b: the verifier's rho from (rt', u') differs from the old one",
              0, polx_iszero(d));
      }
      check("8b: the proof made with the old challenges is rejected by the "
            "verifier", 0, ok && dch_pack_verify(stb_v, pp, pib));
      if(ok) statement_free(stb_v);
      dch_pack_proof_free(pib);
    }
    statement_free(stb_p);
    polxvec_free(rtb);
    polxvec_free(ub);
    witness_free(wb);
    free(Cb);
  }

  /* ---- 8c: the honest proof against a different u ---- */
  {
    statement vst;
    polxvec u_wrong, one;

    polxvec_init(one, DAS_WCOM_RANK, 1);
    polxvec_setzero(one, 0, 1, DAS_WCOM_RANK);
    polxvec_monomial(one, 0, 0, 1);
    polxvec_init(u_wrong, DAS_WCOM_RANK, 1);
    polxvec_add(u_wrong, u, one);
    check("8c: the proof is rejected against a statement for a different u",
          0, das_setup_build_verifier_stmt(vst, &cfg, rt, u_wrong) == 0
             && dch_pack_verify(vst, pp, pi));
    statement_free(vst);
    polxvec_free(u_wrong);
    polxvec_free(one);
  }

  dch_pack_proof_free(pi);
  dch_pack_params_free(pp);

  /* ---- 5/6: Merkle path tampering (no proof involved) ---- */
  {
    size_t nlevels = 0, tt = n_leaves;
    poly *path;

    while(tt > 1){ nlevels++; tt >>= 1; }
    path = _aligned_alloc(64, nlevels*DAS_HASH_DIG*sizeof(poly));

    das_tree_path(wt, n_leaves, 0, path);
    check("honest path for leaf 0 verifies", 1,
          das_tree_verify_path(wt->s[0], kg, DAS_SETUP_O0, DAS_SETUP_O1,
                                n_leaves, 0, path, rt));

    das_tree_path(wt, n_leaves, 0, path);
    path[0]->c[0] += 1; /* corrupt one coefficient of the first sibling */
    check("5: a tampered sibling digest is rejected", 0,
          das_tree_verify_path(wt->s[0], kg, DAS_SETUP_O0, DAS_SETUP_O1,
                                n_leaves, 0, path, rt));

    das_tree_path(wt, n_leaves, 0, path);
    path[0]->c[0] = 511;
    check("6: das_tree_path_is_short accepts digit 511", 1,
          das_tree_path_is_short(path, nlevels*DAS_HASH_DIG));
    path[0]->c[0] = -512;
    check("6: das_tree_path_is_short accepts digit -512", 1,
          das_tree_path_is_short(path, nlevels*DAS_HASH_DIG));
    path[0]->c[0] = 512;
    check("6: das_tree_path_is_short rejects digit 512", 0,
          das_tree_path_is_short(path, nlevels*DAS_HASH_DIG));
    path[0]->c[0] = -513;
    check("6: das_tree_path_is_short rejects digit -513", 0,
          das_tree_path_is_short(path, nlevels*DAS_HASH_DIG));

    free(path);
  }

  /* ---- 7: client download + decompose of a leaf corrupted after the
     tree was built ---- */
  {
    size_t leaf_idx = 3; /* not the leaf 5/6 use */
    size_t nlevels = 0, tt = n_leaves, lens1[1];
    poly *path;
    uint64_t *colbuf;
    witness wcli;

    while(tt > 1){ nlevels++; tt >>= 1; }
    path = _aligned_alloc(64, nlevels*DAS_HASH_DIG*sizeof(poly));
    colbuf = _malloc(N*g*sizeof(uint64_t));
    lens1[0] = kg;
    das_setup_alloc_witness(wcli, 1, lens1);

    das_tree_path(wt, n_leaves, leaf_idx, path);
    das_setup_client_download(colbuf, C, n_leaves, leaf_idx, g);
    das_setup_client_decompose(wcli, colbuf, g);
    check("7: the client's own downloaded+decomposed leaf matches the "
          "prover's witness", 1,
          memcmp(wcli->s[0], wt->s[leaf_idx], kg*sizeof(poly)) == 0);
    check("7: the client-side opening of an honest leaf verifies", 1,
          das_tree_verify_path(wcli->s[0], kg, DAS_SETUP_O0, DAS_SETUP_O1,
                                n_leaves, leaf_idx, path, rt));

    /* corrupt one codeword entry of that leaf (field row 0, column leaf_idx) */
    C[0*n_leaves + leaf_idx] = (C[0*n_leaves + leaf_idx] + 1) % PS_Q;
    das_setup_client_download(colbuf, C, n_leaves, leaf_idx, g);
    das_setup_client_decompose(wcli, colbuf, g);
    check("7: a corrupted leaf is rejected by the client's own opening", 0,
          das_tree_verify_path(wcli->s[0], kg, DAS_SETUP_O0, DAS_SETUP_O1,
                                n_leaves, leaf_idx, path, rt));

    witness_free(wcli);
    free(colbuf);
    free(path);
  }

  statement_free(ist);
  witness_free(wt);
  polxvec_free(rt);
  polxvec_free(u);
  free(C);
  das_key_free();
  comkey_free();

  printf("\n%d unexpected result(s)\n", nfail);
  return nfail;
}
