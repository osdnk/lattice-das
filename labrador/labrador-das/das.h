#ifndef DAS_H
#define DAS_H

#include <stdint.h>
#include <stddef.h>
#include "proofsystem.h"

/*
  Fills witness vectors [0, n_leaves) of wt with the DAS leaf witnesses.

  C is the (g*N) x ncols codeword table over F_q, row-major, values in
  [0, q). Ring element C_{r,i} (r in [0,g)) is field rows r*N..r*N+N-1
  of column i, and leaf i is column i. The prover passes ncols =
  n_leaves; a client with one downloaded column (g*N values) passes
  ncols = n_leaves = 1. wt->n[i] must already be k*g.

    wt->s[i][r*k + t]->c[u] = balanced base-b digit t of C[(r*N + u)*ncols + i]

  Digits are extracted with carry: each raw base-b digit in [0,b) is
  centred to [-b/2, b/2) by subtracting b when it is >= b/2, and the
  induced +1 is carried into the remaining quotient.
*/
void das_load_leaves(
  witness wt,
  const uint64_t *C,
  size_t ncols,
  size_t n_leaves,
  size_t b,
  size_t k,
  size_t g
);

/*
  Computes r = a^{-1} in R_q = Z_q[X]/(X^N+1), via extended Euclid of a
  against the fixed modulus X^N+1 (Labrador has no ring inversion).
  O(N^2), plain int64_t arithmetic mod q, no NTT/CRT.

  Returns 0 and sets r on success. Returns non-zero (r left unset) if a is
  not invertible, i.e. gcd(a, X^N+1) != 1 in Z_q[X] - equivalently a is
  zero in one of the two F_{q^128} components of R_q (q = 5 mod 8). Every
  a with 0 < ||a||_inf < sqrt(q/2) is invertible (LS18, Cor. 1.2). a must
  be refreshed.
*/
int das_ring_inverse(polx r, const polx a);

/*
  The parity challenges rho and gamma: uniform binary ring elements from
  one AES-128-CTR stream keyed by h (st->h after the hash constraints and
  the leaf-commitment constraints, das_append_wcom_cnst, which absorb u).

  Soundness: the difference of two binary elements is a non-zero short
  element, hence a unit (LS18), so each CRT projection pi_c is injective
  on binary elements. A non-codeword row makes its ring row's check a
  non-zero polynomial of degree < d = n_leaves - m in pi_c(rho), and the
  batched sum a non-zero polynomial of degree < g in pi_c(gamma). The
  constraint accepts a non-codeword with probability at most
  (n_leaves/2 + g - 2) * 2^-256 per hash query, assuming the table is
  bound by the leaf commitment u (das_wcom_build): h is derived after u is
  absorbed, and LaBRADOR proves that the witness opens u, so the leaves are
  fixed before rho and gamma are known. This does not use the binding of
  the Merkle root.
*/
void das_derive_challenges(polx rho, polx gamma, const uint8_t h[16]);

/*
  h[0..len) := h_j(rho) = v_j (rho^d j^d - 1)/(rho j - 1) for j in
  [col_start, col_start+len), with one batch inversion. rho_d = rho^d; v
  and jd hold v_j and j^d. Exposed for testing against the scalar
  reference (Rust WeightCtx::fold).

  For a binary rho and len < sqrt(q/2), rho j - 1 is short, so it is
  invertible unless zero, i.e. unless j = 1 and rho = 1. Returns 0, or
  das_ring_inverse's error code in that case.
*/
int das_parity_weights(
  polx *h,
  const polx rho,
  const polx rho_d,
  const int64_t *v,
  const int64_t *jd,
  size_t col_start,
  size_t len
);

/*
  Appends the code-membership constraint of the (g*N) x n_leaves table
  (see das_load_leaves) as the next sparse constraint of st:

    sum_{r<g} gamma^r sum_{j<n_leaves} h_j(rho) C_{r,j} = 0,

  so phi entry r*k+t of leaf i is b^t gamma^r h_i(rho), and leaf i is at
  witness offset i*k*g (as in das_append_hash_cnst). n_leaves is the RS
  code length (< sqrt(q/2)) and m its dimension (1 <= m < n_leaves);
  rho and gamma come from das_derive_challenges.

  As in py_append_constraint, the caller sizes the allocation with
  rqcnstset_init and resets st->rqcnst->nsparse to the number already
  filled; this writes slot nsparse and increments it.

  st->h (initialised by the caller) absorbs a tag, the old st->h, rho,
  gamma and (n_leaves, g, m, b, k), which determine phi.

  Returns 0, or das_parity_weights' error code (rho = 1), in which case
  nothing is appended and st->h is unchanged.
*/
int das_append_parity(
  statement st,
  size_t n_leaves,
  size_t g,
  size_t m,
  size_t b,
  size_t k,
  const polx rho,
  const polx gamma
);

/* Merkle tree.

   n_leaves must be a power of two >= 2. Witness layout, for a tree over
   n_leaves leaves of length kg each:
     vectors [0, n_leaves): the leaves themselves (not written by the
       tree functions - see das_load_leaves)
     vectors [n_leaves, 3*n_leaves-2): digest witnesses for every
       non-root node, DAS_HASH_DIG polys each, in level order starting
       from the leaves' own digests: level 0 (n_leaves entries, the
       leaves' digests) then level 1 (n_leaves/2 entries, digests of
       their parents) etc. down to level log2(n_leaves)-1 (2 entries,
       the two children of the root). A level's entries are stored
       contiguously and in pairing order, so a parent's two children are
       always adjacent in the witness - see das_tree_digest_idx in das.c.
     vectors [3*n_leaves-2, 4*n_leaves-2): the leaf commitment's inner
       digits t^_i, DAS_HASH_DIG polys each (das_wcom_build; see below).
   Tree vectors: 3*n_leaves-2; with the leaf commitment, 4*n_leaves-2.
   Total hash commitment constraints (das_append_hash_cnst): 2*n_leaves-1.

   The tree's matrices live in das_key, a key independent of LaBRADOR's
   comkey: A_0 = das_key[o0 : o0+kg], A_int = das_key[o1 : o1+2*DAS_HASH_DIG]
   must both fit (das_key_init to at least the larger of o0+kg,
   o1+2*DAS_HASH_DIG beforehand); kg and DAS_HASH_DIG must be multiples of
   4 (polxvec_sprod_extension's extension degree). */

#define DAS_HASH_RANK 3    /* digest size, in ring elements */
#define DAS_HASH_DBASE 10  /* log2(digit base): digits are balanced base 2^10 = 1024 */
#define DAS_HASH_DCOUNT 4  /* digits per ring element */
#define DAS_HASH_DIG (DAS_HASH_RANK*DAS_HASH_DCOUNT) /* digest witness length: 12 */

/* Leaf commitment u: rank of the middle layer, and the witness index of its
   first inner-digit vector t^_0. */
#define DAS_WCOM_RANK 5
#define DAS_WCOM_IDX(n_leaves) (3*(n_leaves)-2)

/*
  Builds the tree over the already-populated leaf witnesses wt->s[0 ..
  n_leaves-1] (each length kg, e.g. from das_load_leaves), writing every
  non-root digest witness (see layout above) and the public root digest
  into rt (a polxvec of length DAS_HASH_RANK, caller-initialised via
  polxvec_init(rt, DAS_HASH_RANK, 1)), reduced (centred mod q).
*/
void das_tree_build(
  witness wt,
  size_t kg,
  size_t o0,
  size_t o1,
  size_t n_leaves,
  polxvec rt
);

/*
  Extracts the log2(n_leaves) sibling digest witnesses needed to open
  leaf leaf_idx, from level 0 (the sibling leaf's own digest) up to
  level log2(n_leaves)-1 (the sibling of the path's last internal node,
  i.e. the root's other child). path must have room for
  log2(n_leaves)*DAS_HASH_DIG polys.
*/
void das_tree_path(
  const witness wt,
  size_t n_leaves,
  size_t leaf_idx,
  poly *path
);

/*
  Sampling-client verification: recomputes the path for leaf_idx from its
  already-decomposed columns (leaf_columns, length kg - e.g. from
  das_load_leaves with n_leaves=1) and the sibling digests in path (from
  das_tree_path), and compares the result with rt. Needs only das_key (no
  comkey, witness or statement) - this is what a client that never proves
  calls.

  Rejects up front (das_tree_path_is_short) any path whose sibling digits
  are not balanced base-2^DAS_HASH_DBASE digits.

  Returns 1 if the path verifies, 0 otherwise.
*/
/*
  Returns 1 iff every coefficient of the ndig digest polys in path lies in
  [-2^(DAS_HASH_DBASE-1), 2^(DAS_HASH_DBASE-1)) = [-512, 512), the range
  polxvec_decompose produces for honest digests. Sibling digests come
  from the untrusted builder, so without this check a forged opening
  would only need an A_int-kernel vector with int16 coefficients, far
  above the norm bound the 128-bit internal-hash sizing assumes.
*/
int das_tree_path_is_short(const poly *path, size_t ndig);

int das_tree_verify_path(
  const poly *leaf_columns,
  size_t kg,
  size_t o0,
  size_t o1,
  size_t n_leaves,
  size_t leaf_idx,
  const poly *path,
  const polxvec rt
);

/*
  Appends the 2*n_leaves-1 hash commitment constraints (leaf, internal,
  root) to st->rqcnst, using the same witness layout/indexing
  das_tree_build writes. Follows the same "caller resets the count before
  appending" convention as das_append_parity, but for st->rqcnst->ncom
  (rqcnstset_init's ncommit sizes the allocation).

  rt is the public root digest (from das_tree_build on the prover side;
  the value being proven on the verifier side, which never needs the
  witness or tree - only kg, o0, o1, n_leaves and rt, all public).

  Absorbed into st->h in the style of py_append_constraint (every
  offset, phi entry and b), generalized to comcnst.
*/
void das_append_hash_cnst(
  statement st,
  size_t kg,
  size_t o0,
  size_t o1,
  size_t n_leaves,
  const polxvec rt
);

/*
  Leaf commitment, a layered Ajtai commitment to every leaf, independent of
  the Merkle tree (it uses LaBRADOR's comkey, never das_key):

    inner   t_i = A_w * leaf_i,  A_w = comkey[ow : ow+kg], rank DAS_HASH_RANK,
            t^_i = G^{-1}(t_i): balanced base 2^DAS_HASH_DBASE, DAS_HASH_DCOUNT
            digits (DAS_HASH_DIG polys), witness vector DAS_WCOM_IDX(n)+i
    middle  u = B_w * [t^_0 | ... | t^_{n-1}],  B_w = comkey[ob : ob+n*DAS_HASH_DIG],
            rank DAS_WCOM_RANK, public (no outer layer)

  das_wcom_build writes the t^_i into wt (the leaves wt->s[0..n_leaves-1]
  must already be loaded) and sets u (polxvec_init(u, DAS_WCOM_RANK, 1)),
  reduced (centred mod q).
  comkey must cover ow+kg and ob+n_leaves*DAS_HASH_DIG.

  das_append_wcom_cnst appends the n_leaves inner constraints
  A_w*leaf_i - G*t^_i = 0 and the middle constraint B_w*t^ = u (n_leaves+1
  comcnsts, same "caller resets ncom" convention as das_append_hash_cnst),
  and absorbs a tag, the old st->h, (n_leaves, kg, DAS_WCOM_RANK) and every
  constraint (offsets, phi, b = u) into st->h. Call it after
  das_append_hash_cnst and before das_derive_challenges, so rho and gamma
  depend on u. The verifier calls it with the u it received.
*/
void das_wcom_build(
  witness wt,
  size_t kg,
  size_t ow,
  size_t ob,
  size_t n_leaves,
  polxvec u
);

void das_append_wcom_cnst(
  statement st,
  size_t kg,
  size_t ow,
  size_t ob,
  size_t n_leaves,
  const polxvec u
);

#endif
