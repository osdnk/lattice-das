/*
  Setup shared by bench_das.c and check_das.c: allocation, statement
  shapes, constants and the honest pipeline (data -> codeword -> leaves ->
  tree -> hash constraints -> leaf commitment u -> rho, gamma -> parity
  constraint).

  Keys: the tree's matrices are in das_key; the leaf commitment and
  LaBRADOR use comkey. Call das_setup_init_keys before anything else.

  The codeword is a (g*N) x n_leaves table over F_q, row-major, with each
  row an RS[n_leaves, n_leaves/2] codeword. Column i (g ring elements) is
  leaf i.
*/
#ifndef DAS_SETUP_H
#define DAS_SETUP_H

#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "data.h"
#include "proofsystem.h"
#include "constraints.h"
#include "comkey.h"
#include "das.h"
#include "dachshund.h"
#include "malloc.h"
#include "das_encode.h"

/* Leaf decomposition (DK digits in base DB), the tree's das_key offsets
   (O1: A_int, O0: A_0) and the leaf commitment's comkey offsets (OW: A_w,
   OB: B_w). */
#define DAS_SETUP_DK 4
#define DAS_SETUP_DB 1024
#define DAS_SETUP_O1 0
#define DAS_SETUP_O0 24
#define DAS_SETUP_OW 0
#define DAS_SETUP_OB 0

/* Certified norm bounds, within the 128-bit binding limits from
   scripts/merkle_params_sizing.py (independent of g). */
#define DAS_SETUP_LEAF_NORMSQ_REQ 304204627573060ULL
#define DAS_SETUP_DIGEST_NORMSQ_REQ 153244308584425ULL

typedef struct {
  size_t n_leaves, g;
} das_setup_cfg;

/* Witness vectors and commitment constraints of an n_leaves config:
   leaves, tree digests, leaf-commitment digits / tree + leaf commitment. */
#define DAS_SETUP_NVEC(n) (4*(n)-2)
#define DAS_SETUP_NCOM(n) (3*(n))

/* das_key for the tree (largest g), and comkey for the leaf commitment
   (largest g and n_leaves). comkey is grown to the same length as before
   the leaf commitment when that is larger, so that no comkey generation
   moves into the timed prover. */
static inline void das_setup_init_keys(size_t g_max, size_t n_max){
  size_t kg = DAS_SETUP_DK*g_max;
  size_t tree = DAS_SETUP_O0 + kg > DAS_SETUP_O1 + 2*DAS_HASH_DIG ?
                DAS_SETUP_O0 + kg : DAS_SETUP_O1 + 2*DAS_HASH_DIG;
  size_t ck = tree;

  if(DAS_SETUP_OW + kg > ck) ck = DAS_SETUP_OW + kg;
  if(DAS_SETUP_OB + n_max*DAS_HASH_DIG > ck) ck = DAS_SETUP_OB + n_max*DAS_HASH_DIG;
  das_key_init(tree);
  comkey_init(ck);
}

static inline uint64_t das_setup_splitmix64(uint64_t *state){
  uint64_t z = (*state += 0x9E3779B97F4A7C15ULL);
  z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
  z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
  return z ^ (z >> 31);
}

/* Allocates the witness in one block, zeroed so it is pre-faulted before
   any timed write. */
static inline void das_setup_alloc_witness(witness wt, size_t nvec, const size_t *lens){
  size_t i, nn = 0;
  witness_init(wt, nvec, nvec);
  for(i=0;i<nvec;i++){ wt->n[i] = lens[i]; nn += lens[i]; }
  wt->s[0] = _aligned_alloc(64, nn*sizeof(poly));
  memset(wt->s[0], 0, nn*sizeof(poly));
  for(i=1;i<nvec;i++) wt->s[i] = &wt->s[i-1][wt->n[i-1]];
}

/* Allocates wt with the leaf, digest and leaf-commitment vectors of an
   n_leaves/g config. Leaf i sits at witness offset i*DK*g, the layout
   das_append_parity, das_append_hash_cnst and das_append_wcom_cnst all
   derive themselves. */
static inline void das_setup_alloc(size_t n_leaves, size_t g, witness wt){
  size_t kg = DAS_SETUP_DK*g, nvec = DAS_SETUP_NVEC(n_leaves);
  size_t *lens = _malloc(nvec*sizeof(size_t));
  size_t i;

  for(i=0;i<n_leaves;i++) lens[i] = kg;
  for(i=n_leaves;i<nvec;i++) lens[i] = DAS_HASH_DIG;

  das_setup_alloc_witness(wt, nvec, lens);
  free(lens);
}

/* Seeded random data -> RS codeword, (g*N) x n_leaves row-major (see the
   file header). NULL on failure. */
static inline uint64_t *das_setup_encode(size_t n_leaves, size_t g, uint64_t seed){
  size_t rows = g*N, m = n_leaves/2;
  uint64_t *data, *C;
  size_t i;

  data = _malloc(rows*m*sizeof(uint64_t));
  for(i=0;i<rows*m;i++) data[i] = das_setup_splitmix64(&seed) % PS_Q;

  C = _malloc(rows*n_leaves*sizeof(uint64_t));
  if(das_encode_table(C, data, rows, m, n_leaves) != 0){
    free(data);
    free(C);
    return NULL;
  }
  free(data);
  return C;
}

/* Declares ist's vector shapes and norms with empty constraint sets; the
   caller appends the hash and parity constraints. */
static inline void das_setup_init_statement(statement ist, size_t n_leaves, size_t g){
  size_t kg = DAS_SETUP_DK*g, nvec = DAS_SETUP_NVEC(n_leaves);
  size_t i;

  statement_init(ist, nvec, nvec);
  for(i=0;i<n_leaves;i++){
    ist->n[i] = kg;
    ist->normsq[i] = (uint64_t) kg*N*(DAS_SETUP_DB/2)*(DAS_SETUP_DB/2);
    ist->normsq_req[i] = DAS_SETUP_LEAF_NORMSQ_REQ;
    ist->normty[i] = L2APPROX;
  }
  for(i=n_leaves;i<nvec;i++){
    ist->n[i] = DAS_HASH_DIG;
    ist->normsq[i] = 12ULL*256*512*512;
    ist->normsq_req[i] = DAS_SETUP_DIGEST_NORMSQ_REQ;
    ist->normty[i] = L2APPROX;
  }
  rqcnstset_init(ist->rqcnst, 1, DAS_SETUP_NCOM(n_leaves));
  ist->rqcnst->nsparse = 0;
  ist->rqcnst->ncom = 0;
  zqcnstset_init(ist->zqcnst, 0, 0, 0, 0, 0);
  memset(ist->h, 0, 16);
}

/* The statement's commitment part from public data, in Fiat-Shamir order:
   hash constraints (rt), then leaf-commitment constraints (u). st->h is
   then the key of rho and gamma. */
static inline void das_setup_append_commitments(
  statement st, const das_setup_cfg *cfg, const polxvec rt, const polxvec u
)
{
  size_t n_leaves = cfg->n_leaves, kg = DAS_SETUP_DK*cfg->g;

  das_append_hash_cnst(st, kg, DAS_SETUP_O0, DAS_SETUP_O1, n_leaves, rt);
  das_append_wcom_cnst(st, kg, DAS_SETUP_OW, DAS_SETUP_OB, n_leaves, u);
}

/* Honest pipeline in Fiat-Shamir order: leaves -> tree (rt) -> leaf
   commitment (u) -> hash and leaf-commitment constraints -> rho, gamma ->
   parity. wt, ist, rt (DAS_HASH_RANK) and u (DAS_WCOM_RANK) must be
   initialised. The witness is not modified after das_wcom_build. Returns 0
   on success. */
static inline int das_setup_build_honest(
  const das_setup_cfg *cfg, const uint64_t *C, witness wt, statement ist,
  polxvec rt, polxvec u
)
{
  size_t n_leaves = cfg->n_leaves, g = cfg->g;
  size_t kg = DAS_SETUP_DK*g, m = n_leaves/2;
  polx rho, gamma;

  das_load_leaves(wt, C, n_leaves, n_leaves, DAS_SETUP_DB, DAS_SETUP_DK, g);
  das_tree_build(wt, kg, DAS_SETUP_O0, DAS_SETUP_O1, n_leaves, rt);
  das_wcom_build(wt, kg, DAS_SETUP_OW, DAS_SETUP_OB, n_leaves, u);

  das_setup_append_commitments(ist, cfg, rt, u);
  das_derive_challenges(rho, gamma, ist->h);
  return das_append_parity(ist, n_leaves, g, m, DAS_SETUP_DB, DAS_SETUP_DK, rho, gamma);
}

/* The verifier's statement from public data only (config, rt and u), in
   the prover's Fiat-Shamir order. Returns 0 on success. */
static inline int das_setup_build_verifier_stmt(
  statement vst, const das_setup_cfg *cfg, const polxvec rt, const polxvec u
)
{
  size_t n_leaves = cfg->n_leaves, g = cfg->g, m = n_leaves/2;
  polx rho, gamma;

  das_setup_init_statement(vst, n_leaves, g);
  das_setup_append_commitments(vst, cfg, rt, u);
  das_derive_challenges(rho, gamma, vst->h);
  return das_append_parity(vst, n_leaves, g, m, DAS_SETUP_DB, DAS_SETUP_DK, rho, gamma);
}

/* Client download: column leaf_idx of C (g*N values, one per field row)
   into colbuf. */
static inline void das_setup_client_download(
  uint64_t *colbuf, const uint64_t *C, size_t n_leaves, size_t leaf_idx, size_t g
)
{
  size_t row;

  for(row=0;row<g*N;row++) colbuf[row] = C[row*n_leaves + leaf_idx];
}

/* Client decomposition of a downloaded leaf into the one-vector wcli. */
static inline void das_setup_client_decompose(witness wcli, const uint64_t *colbuf, size_t g){
  das_load_leaves(wcli, colbuf, 1, 1, DAS_SETUP_DB, DAS_SETUP_DK, g);
}

#endif
