#include "das.h"
#include "data.h"
#include "polz.h"
#include "constraints.h"
#include "comkey.h"
#include "fips202.h"
#include "aesctr.h"
#include "poly.h"
#include "malloc.h"

void das_load_leaves(
  witness wt,
  const uint64_t *C,
  size_t ncols,
  size_t n_leaves,
  size_t b,
  size_t k,
  size_t g
)
{
  size_t i, r, t, u;
  int64_t rem, d, carry;
  int64_t bb = (int64_t) b;
  int64_t half = bb/2;

  /* leaf loop innermost, so C is read sequentially */
  for(r=0;r<g;r++){
    for(u=0;u<N;u++){
      for(i=0;i<n_leaves;i++){
        rem = (int64_t) C[(r*N + u)*ncols + i];
        for(t=0;t<k;t++){
          d = rem % bb;
          rem /= bb;
          carry = (d >= half) ? 1 : 0;
          d -= carry * bb;
          rem += carry;
          wt->s[i][r*k + t]->c[u] = (int16_t) d;
        }
      }
    }
  }
}

/* ---- ring inversion: extended Euclid over plain int64_t arrays, mod q,
   working in Z_q[X] (not reduced mod X^N+1) until the very end. Buffers
   are sized RN2 = 2N+1 throughout: generous enough that no intermediate
   product or Bezout coefficient can silently overflow the buffer,
   independent of the exact (textbook) degree bound one could derive for
   this specific case - correctness here is worth more than the constant
   factor this costs, since this runs once per proof. */

#define RQ_Q ((int64_t) PS_Q)
#define RN2 (2*N+1)

static int64_t rq_add(int64_t a, int64_t b){
  int64_t r = a+b;
  if(r >= RQ_Q) r -= RQ_Q;
  return r;
}

static int64_t rq_sub(int64_t a, int64_t b){
  int64_t r = a-b;
  if(r < 0) r += RQ_Q;
  return r;
}

static int64_t rq_mul(int64_t a, int64_t b){
  return (int64_t) (((__int128) a * (__int128) b) % (__int128) RQ_Q);
}

/* a^e mod q, a assumed already in [0,q) */
static int64_t rq_powmod(int64_t a, uint64_t e){
  int64_t r = 1;
  while(e){
    if(e & 1) r = rq_mul(r,a);
    a = rq_mul(a,a);
    e >>= 1;
  }
  return r;
}

/* scalar inverse mod q (q prime): Fermat, a^(q-2). a must be nonzero. */
static int64_t rq_inv_scalar(int64_t a){
  return rq_powmod(a, (uint64_t) (RQ_Q-2));
}

static int rq_deg(const int64_t *a, int len){
  int i;
  for(i=len-1;i>=0;i--){
    if(a[i]) return i;
  }
  return -1;
}

/*
  r := a mod b (length len each, zero-padded above true degree);
  q := a div b if q != NULL. b must be non-zero.
*/
static void rq_divmod(int64_t *r, int64_t *q, const int64_t *a, const int64_t *b, int len){
  int64_t work[RN2], leadinv, c;
  int db, d, k;

  db = rq_deg(b, len);
  leadinv = rq_inv_scalar(b[db]);

  for(k=0;k<len;k++) work[k] = a[k];
  if(q){
    for(k=0;k<len;k++) q[k] = 0;
  }

  for(d=len-1; d>=db; d--){
    if(work[d] == 0) continue;
    c = rq_mul(work[d], leadinv);
    if(q && d-db < len) q[d-db] = c;
    for(k=0; k<=db && d-db+k<len; k++){
      work[d-db+k] = rq_sub(work[d-db+k], rq_mul(c, b[k]));
    }
  }

  for(k=0;k<len;k++) r[k] = work[k];
}

/* r := a*b, full convolution (no reduction), truncated to length len -
   safe as long as len is large enough that deg(a)+deg(b) < len, which
   holds for every call site below (len = RN2 there). */
static void rq_mulpoly(int64_t *r, const int64_t *a, const int64_t *b, int len){
  int64_t prod[RN2];
  int i,k;

  for(i=0;i<len;i++) prod[i] = 0;
  for(i=0;i<len;i++){
    if(a[i] == 0) continue;
    for(k=0;k<len-i;k++){
      if(b[k] == 0) continue;
      prod[i+k] = rq_add(prod[i+k], rq_mul(a[i], b[k]));
    }
  }
  for(i=0;i<len;i++) r[i] = prod[i];
}

static void rq_subpoly(int64_t *r, const int64_t *a, const int64_t *b, int len){
  int i;
  for(i=0;i<len;i++) r[i] = rq_sub(a[i], b[i]);
}

/*
  inv := a^{-1} mod (X^N+1, q), for a of degree < N (length-N array, values
  in [0,q)). Extended Euclid against the fixed modulus M = X^N+1. Returns
  0 on success, non-zero if gcd(a, M) != 1 (a not invertible).
*/
static int rq_ext_euclid_inverse(int64_t *inv, const int64_t *a){
  int64_t r0[RN2], r1[RN2], r2[RN2];
  int64_t t0[RN2], t1[RN2], t2[RN2];
  int64_t quo[RN2], tmp[RN2], mbuf[RN2], reduced[RN2];
  int i, d1;
  int64_t leadinv;

  for(i=0;i<RN2;i++){
    r0[i] = 0; r1[i] = 0; t0[i] = 0; t1[i] = 0;
  }
  r0[0] = 1; r0[N] = 1;             /* M = X^N + 1 */
  for(i=0;i<N;i++) r1[i] = a[i];    /* a, degree < N */
  t1[0] = 1;                        /* t1 = 1, t0 = 0 */

  d1 = rq_deg(r1, RN2);
  while(d1 >= 0){
    rq_divmod(r2, quo, r0, r1, RN2);
    rq_mulpoly(tmp, quo, t1, RN2);
    rq_subpoly(t2, t0, tmp, RN2);

    for(i=0;i<RN2;i++){
      r0[i] = r1[i]; r1[i] = r2[i];
      t0[i] = t1[i]; t1[i] = t2[i];
    }
    d1 = rq_deg(r1, RN2);
  }

  /* r0 = gcd(a, M); a is invertible iff this is a non-zero constant */
  if(rq_deg(r0, RN2) != 0){
    return 1;
  }
  leadinv = rq_inv_scalar(r0[0]);

  /* t0 satisfies t0*a = r0 (mod nothing - exact identity in Z_q[X]), so
     a^{-1} = t0 * leadinv, reduced mod M. Reduce unconditionally rather
     than relying on a degree bound for t0. */
  for(i=0;i<RN2;i++) mbuf[i] = 0;
  mbuf[0] = 1; mbuf[N] = 1;
  rq_divmod(reduced, NULL, t0, mbuf, RN2);

  for(i=0;i<N;i++) inv[i] = rq_mul(reduced[i], leadinv);
  return 0;
}

int das_ring_inverse(polx r, const polx a){
  polz az, iz;
  zz c;
  int64_t abuf[N], invbuf[N];
  int i, ret;

  polz_frompolx(az, a);
  polz_center(az);
  for(i=0;i<N;i++){
    polz_getcoeff(c, az, i);
    abuf[i] = int64_fromzz(c);
    if(abuf[i] < 0) abuf[i] += RQ_Q;
  }

  ret = rq_ext_euclid_inverse(invbuf, abuf);
  if(ret) return ret;

  for(i=0;i<N;i++){
    zz_fromint64(c, invbuf[i]);
    polz_setcoeff(iz, c, i);
  }
  polz_center(iz);
  polz_topolx(r, iz);
  return 0;
}

/* ---- ring parity constraint ------------------------------------------ */

/*
  r := a*b, refreshed, exact for refreshed a and b. A plain polx_mul of two
  full-size elements can reach N*(q/2)^2 = 2^82, past the +-2^80 CRT range
  (powers of a binary rho do). b is split into 19-bit halves so each
  partial product stays below ~2^64. r may alias a or b.
*/
#define DAS_MUL_SPLIT 19

static void das_mul_exact(polx r, const polx a, const polx b){
  polz bz, lz, hz;
  zz c;
  polx bl, bh, pl, ph;
  int64_t x, lo, hi;
  const int64_t base = (int64_t) 1 << DAS_MUL_SPLIT;
  int i;

  polz_frompolx(bz, b);
  polz_center(bz);
  for(i=0;i<N;i++){
    polz_getcoeff(c, bz, i);
    x = int64_fromzz(c);
    /* balanced split: lo in [-base/2, base/2) */
    lo = ((x % base) + base) % base;
    if(lo >= base/2) lo -= base;
    hi = (x - lo) / base;
    zz_fromint64(c, lo);
    polz_setcoeff(lz, c, i);
    zz_fromint64(c, hi);
    polz_setcoeff(hz, c, i);
  }
  polz_topolx(bl, lz);
  polz_topolx(bh, hz);

  polx_mul(pl, a, bl);
  polx_refresh(pl);
  polx_mul(ph, a, bh);
  polx_refresh(ph);
  polx_scale(ph, ph, base);
  polx_add(r, pl, ph);
  polx_refresh(r);
}

/*
  v[j] = barycentric weight for the ell equally-spaced evaluation points
  0..ell-1: v[j] = (-1)^(ell-1-j) / (j! * (ell-1-j)!) mod q, matching the
  Rust WeightCtx::new (rs-encode/src/rs_encode.rs) - recomputed here in C
  per the decision not to depend on rs-encode from Labrador.
*/
static void das_compute_v(int64_t *v, size_t ell){
  int64_t *fact, *invfact, x;
  size_t i;

  fact = _malloc(ell * sizeof(int64_t));
  invfact = _malloc(ell * sizeof(int64_t));

  fact[0] = 1;
  for(i=1;i<ell;i++) fact[i] = rq_mul(fact[i-1], (int64_t) i);

  invfact[ell-1] = rq_inv_scalar(fact[ell-1]);
  for(i=ell-1;i>0;i--) invfact[i-1] = rq_mul(invfact[i], (int64_t) i);

  for(i=0;i<ell;i++){
    x = rq_mul(invfact[i], invfact[ell-1-i]);
    v[i] = ((ell-1-i) & 1) ? rq_sub(0, x) : x;
  }

  free(fact);
  free(invfact);
}

/* jd[j] = j^d mod q, for j in [0, ell). */
static void das_compute_pow_table(int64_t *jd, size_t ell, uint64_t d){
  size_t j;
  for(j=0;j<ell;j++) jd[j] = rq_powmod((int64_t) j, d);
}

/* domain label for the challenge stream; its key (st->h after the hash
   and leaf-commitment constraints) is used by no other sampler */
#define DAS_CHAL_NONCE 0x4441532D63686C32ULL /* "DAS-chl2" */

/* r[0..len) := uniform binary polys from AES-128-CTR(key, nonce),
   one bit per coefficient */
static void das_binary(poly *r, size_t len, const uint8_t key[16], uint64_t nonce){
  aes128ctr_ctx aesctx;
  size_t nbytes = len*(N/8);
  size_t nblocks = (nbytes + AES128CTR_BLOCKBYTES-1)/AES128CTR_BLOCKBYTES;
  uint8_t *buf = _malloc(nblocks*AES128CTR_BLOCKBYTES);
  size_t i, u;

  aes128ctr_init(&aesctx, key, nonce);
  aes128ctr_squeezeblocks(buf, nblocks, &aesctx);
  for(i=0;i<len;i++){
    for(u=0;u<N;u++){
      r[i]->c[u] = (int16_t) ((buf[i*(N/8) + u/8] >> (u%8)) & 1);
    }
  }
  free(buf);
}

void das_derive_challenges(polx rho, polx gamma, const uint8_t h[16]){
  __attribute__((aligned(64))) poly p[2];

  das_binary(p, 2, h, DAS_CHAL_NONCE);
  /* width: E[c^2] = 1/2 for a uniform {0,1} coefficient */
  polx_frompoly(rho, p[0], 0.5);
  polx_frompoly(gamma, p[1], 0.5);
}

int das_parity_weights(
  polx *h,
  const polx rho,
  const polx rho_d,
  const int64_t *v,
  const int64_t *jd,
  size_t col_start,
  size_t len
)
{
  polx one, numer, vconst, invlast, running;
  polx *denom, *prefix, *invdenom;
  size_t jj;
  long jjl;
  int ret;

  /* heap-allocated, not a VLA: struct polx_str needs 64-byte alignment
     for its AVX-512 loads/stores, which a stack VLA is not guaranteed to
     honour (unlike a fixed-size array, whose alignment the compiler can
     bake into the frame layout at compile time) - see _aligned_alloc use
     elsewhere in this codebase for the same reason (e.g. witness_init,
     ldr_tail_reduce's chalx_amortize). */
  denom = _aligned_alloc(64, len*sizeof(polx));
  prefix = _aligned_alloc(64, len*sizeof(polx));
  invdenom = _aligned_alloc(64, len*sizeof(polx));

  polx_monomial(one, 0, 1);

  /* denom = rho*j - 1 is short (|c| <= j), so its products with refreshed
     values stay far inside the CRT range and need no das_mul_exact */
  for(jj=0;jj<len;jj++){
    polx_scale(denom[jj], rho, (int64_t) (col_start+jj));
    polx_sub(denom[jj], denom[jj], one);
  }

  polx_copy(prefix[0], denom[0]);
  for(jj=1;jj<len;jj++){
    polx_mul(prefix[jj], prefix[jj-1], denom[jj]);
    polx_refresh(prefix[jj]);
  }

  ret = das_ring_inverse(invlast, prefix[len-1]);
  if(!ret){
    polx_copy(running, invlast);
    for(jjl=(long)len-1; jjl>=1; jjl--){
      jj = (size_t) jjl;
      das_mul_exact(invdenom[jj], running, prefix[jj-1]);
      polx_mul(running, running, denom[jj]);
      polx_refresh(running);
    }
    polx_copy(invdenom[0], running);

    for(jj=0;jj<len;jj++){
      /* v_j folded into the numerator, v_j*j^d*rho^d - v_j, so it costs no
         extra refresh. polx holds an integer polynomial in CRT form, not
         a residue mod q: reduce after scaling by v_j*j^d (up to q) or the
         product below exceeds the CRT range. */
      polx_scale(numer, rho_d, rq_mul(v[col_start+jj], jd[col_start+jj]));
      polx_monomial(vconst, 0, v[col_start+jj]);
      polx_sub(numer, numer, vconst);
      polx_refresh(numer);
      das_mul_exact(h[jj], numer, invdenom[jj]);
    }
  }

  free(denom);
  free(prefix);
  free(invdenom);
  return ret;
}

/* absorbs x as 8 little-endian bytes, independent of the platform's
   size_t width and byte order */
static void das_absorb_u64(shake128incctx *shakectx, uint64_t x){
  uint8_t buf[8];
  int i;

  for(i=0;i<8;i++) buf[i] = (uint8_t) (x >> (8*i));
  shake128_inc_absorb(shakectx, buf, 8);
}

/* domain tag of the parity constraint's statement-hash encoding */
static const uint8_t das_parity_tag[] = "das-parity";

int das_append_parity(
  statement st,
  size_t n_leaves,
  size_t g,
  size_t m,
  size_t b,
  size_t k,
  const polx rho,
  const polx gamma
)
{
  size_t d, i, r, t, kg;
  int64_t *v, *jd, bpow;
  polx rho_d, base, tmp;
  polx *h, *gpow;
  sparsecnst *cnst;
  uint64_t e;
  int ret;
  polz tz[1];
  __attribute__((aligned(16))) uint8_t hashbuf[POLZBYTES];
  shake128incctx shakectx;

  d = n_leaves - m;
  kg = k*g;

  v = _malloc(n_leaves * sizeof(int64_t));
  jd = _malloc(n_leaves * sizeof(int64_t));
  das_compute_v(v, n_leaves);
  das_compute_pow_table(jd, n_leaves, d);

  /* rho_d = rho^d by square-and-multiply; the powers are full-size, so
     every product needs das_mul_exact */
  polx_copy(base, rho);
  polx_monomial(rho_d, 0, 1);
  e = d;
  while(e){
    if(e & 1) das_mul_exact(rho_d, rho_d, base);
    e >>= 1;
    if(e) das_mul_exact(base, base, base);
  }

  /* on failure (rho = 1) nothing is appended and st->h is unchanged */
  h = _aligned_alloc(64, n_leaves*sizeof(polx));
  ret = das_parity_weights(h, rho, rho_d, v, jd, 0, n_leaves);
  free(v);
  free(jd);
  if(ret){
    free(h);
    return ret;
  }

  /* gpow[r] = gamma^r; gamma is binary, so a plain polx_mul is exact */
  gpow = _aligned_alloc(64, g*sizeof(polx));
  polx_monomial(gpow[0], 0, 1);
  if(g > 1) polx_copy(gpow[1], gamma);
  for(r=2;r<g;r++){
    polx_mul(gpow[r], gpow[r-1], gamma);
    polx_refresh(gpow[r]);
  }

  cnst = &st->rqcnst->sparse[st->rqcnst->nsparse];
  st->rqcnst->nsparse++;
  st->rqcnst->sparse_nchal += 1; /* rank 1 */

  sparsecnst_init(*cnst, 1);
  linfunc_init((*cnst)->lin, 1, n_leaves, n_leaves);

  /* statement hash: phi, b = 0 and the offsets are fixed by (rho, gamma,
     n_leaves, g, m, b, k), so absorb those instead of phi: tag, old st->h,
     rho, gamma (bit-packed polz), then the parameters as LE uint64s */
  shake128_inc_init(&shakectx);
  shake128_inc_absorb(&shakectx, das_parity_tag, sizeof(das_parity_tag));
  shake128_inc_absorb(&shakectx, st->h, 16);
  polz_frompolx(tz[0], rho);
  polz_bitpack(hashbuf, tz[0]);
  shake128_inc_absorb(&shakectx, hashbuf, POLZBYTES);
  polz_frompolx(tz[0], gamma);
  polz_bitpack(hashbuf, tz[0]);
  shake128_inc_absorb(&shakectx, hashbuf, POLZBYTES);
  das_absorb_u64(&shakectx, n_leaves);
  das_absorb_u64(&shakectx, g);
  das_absorb_u64(&shakectx, m);
  das_absorb_u64(&shakectx, b);
  das_absorb_u64(&shakectx, k);
  shake128_inc_finalize(&shakectx);
  shake128_inc_squeeze(st->h, 16, &shakectx);

  /* phi[i][r*k+t] = b^t gamma^r h_i(rho), matching das_load_leaves */
  for(i=0;i<n_leaves;i++){
    (*cnst)->lin->off[i] = i*kg;
    polxvec_init((*cnst)->lin->phi[i], kg, 1);

    for(r=0;r<g;r++){
      polxvec tv, dst;

      if(r == 0) polx_copy(tmp, h[i]);
      else das_mul_exact(tmp, gpow[r], h[i]);
      polxvec_init_frompolx(tv, tmp);
      bpow = 1;
      for(t=0;t<k;t++){
        polxvec_init_subvec2(dst, (*cnst)->lin->phi[i], r*k+t, 1, 1);
        polxvec_scale(dst, tv, bpow);
        /* keep phi entries reduced mod q, as py_append_constraint does,
           so Labrador's <phi, w> stays within the CRT range */
        if(t > 0) polxvec_refresh(dst);
        bpow *= (int64_t) b;
      }
    }
  }

  free(h);
  free(gpow);
  return 0;
}

/* ---- Merkle tree ----------------------------------------------------- */

static size_t das_tree_nlevels(size_t n_leaves){
  size_t nlevels = 0, t = n_leaves;
  while(t > 1){ nlevels++; t >>= 1; }
  return nlevels;
}

/*
  Witness vector index of the digest at `level` (0 = the leaves' own
  digests, das_tree_nlevels(n_leaves)-1 = the root's two children),
  position `pos` in [0, n_leaves >> level).
*/
static size_t das_tree_digest_idx(size_t n_leaves, size_t level, size_t pos){
  size_t off = 0, sz = n_leaves, l;
  for(l=0; l<level; l++){
    off += sz;
    sz >>= 1;
  }
  return n_leaves + off + pos;
}

/* poly offset (into the flattened witness) of that same digest */
static size_t das_tree_digest_off(size_t n_leaves, size_t kg, size_t level, size_t pos){
  return n_leaves*kg + (das_tree_digest_idx(n_leaves, level, pos) - n_leaves)*DAS_HASH_DIG;
}

void das_tree_build(
  witness wt,
  size_t kg,
  size_t o0,
  size_t o1,
  size_t n_leaves,
  polxvec rt
)
{
  size_t nlevels, level, i, pos;
  polxvec a0_sv, aint_sv, u, pair, w_sv;

  nlevels = das_tree_nlevels(n_leaves);

  polxvec_init_subvec2(a0_sv, das_key, o0, 1, das_key->len - o0);
  polxvec_init(u, DAS_HASH_RANK, 1);
  polxvec_init(w_sv, kg, 1);

  for(i=0;i<n_leaves;i++){
    polxvec_frompolyvec(w_sv, wt->s[i], 1, kg, 1);
    polxvec_sprod_extension(u, a0_sv, w_sv);
    polxvec_decompose(wt->s[das_tree_digest_idx(n_leaves, 0, i)], u,
                      DAS_HASH_RANK, DAS_HASH_DCOUNT, DAS_HASH_DBASE);
  }
  polxvec_free(w_sv);

  polxvec_init_subvec2(aint_sv, das_key, o1, 1, das_key->len - o1);
  polxvec_init(pair, 2*DAS_HASH_DIG, 1);

  for(level=1; level<nlevels; level++){
    size_t levelsize = n_leaves >> level;
    for(pos=0; pos<levelsize; pos++){
      size_t left_idx = das_tree_digest_idx(n_leaves, level-1, 2*pos);
      polxvec_frompolyvec(pair, wt->s[left_idx], 1, 2*DAS_HASH_DIG, 1);
      polxvec_sprod_extension(u, aint_sv, pair);
      polxvec_decompose(wt->s[das_tree_digest_idx(n_leaves, level, pos)], u,
                        DAS_HASH_RANK, DAS_HASH_DCOUNT, DAS_HASH_DBASE);
    }
  }

  {
    size_t left_idx = das_tree_digest_idx(n_leaves, nlevels-1, 0);
    polxvec_frompolyvec(pair, wt->s[left_idx], 1, 2*DAS_HASH_DIG, 1);
    polxvec_sprod_extension(rt, aint_sv, pair);
    /* centred mod q: rt is public, LOGQ bits per coefficient */
    polxvec_refresh(rt);
  }

  polxvec_free(u);
  polxvec_free(pair);
}

void das_tree_path(
  const witness wt,
  size_t n_leaves,
  size_t leaf_idx,
  poly *path
)
{
  size_t nlevels, level, pos, sibling_pos, sibling_idx;

  nlevels = das_tree_nlevels(n_leaves);
  for(level=0; level<nlevels; level++){
    pos = leaf_idx >> level;
    sibling_pos = pos ^ 1;
    sibling_idx = das_tree_digest_idx(n_leaves, level, sibling_pos);
    polyvec_copy(&path[level*DAS_HASH_DIG], wt->s[sibling_idx], 1, 1, DAS_HASH_DIG);
  }
}

/* see das.h */
int das_tree_path_is_short(const poly *path, size_t ndig){
  const int16_t half = 1 << (DAS_HASH_DBASE - 1);
  size_t i, r;

  for(i=0;i<ndig;i++){
    for(r=0;r<N;r++){
      int16_t c = path[i]->c[r];
      if(c < -half || c >= half) return 0;
    }
  }
  return 1;
}

int das_tree_verify_path(
  const poly *leaf_columns,
  size_t kg,
  size_t o0,
  size_t o1,
  size_t n_leaves,
  size_t leaf_idx,
  const poly *path,
  const polxvec rt
)
{
  size_t nlevels, level, pos;
  /* a0_sv/aint_sv are views into das_key (polxvec_init_subvec2), not
     owning allocations - never polxvec_free() those, only u/leafv/pair
     (from polxvec_init) below. */
  polxvec a0_sv, aint_sv, u, leafv, pair, diff;
  poly cur[DAS_HASH_DIG], pairbuf[2*DAS_HASH_DIG];
  int match;

  nlevels = das_tree_nlevels(n_leaves);

  if(!das_tree_path_is_short(path, nlevels*DAS_HASH_DIG)) return 0;

  polxvec_init_subvec2(a0_sv, das_key, o0, 1, das_key->len - o0);
  polxvec_init_subvec2(aint_sv, das_key, o1, 1, das_key->len - o1);
  polxvec_init(u, DAS_HASH_RANK, 1);
  polxvec_init(leafv, kg, 1);
  polxvec_init(pair, 2*DAS_HASH_DIG, 1);

  polxvec_frompolyvec(leafv, leaf_columns, 1, kg, 1);
  polxvec_sprod_extension(u, a0_sv, leafv);
  polxvec_decompose(cur, u, DAS_HASH_RANK, DAS_HASH_DCOUNT, DAS_HASH_DBASE);

  for(level=0; level<nlevels; level++){
    pos = leaf_idx >> level;
    if(pos % 2 == 0){
      polyvec_copy(pairbuf, cur, 1, 1, DAS_HASH_DIG);
      polyvec_copy(&pairbuf[DAS_HASH_DIG], &path[level*DAS_HASH_DIG], 1, 1, DAS_HASH_DIG);
    }
    else{
      polyvec_copy(pairbuf, &path[level*DAS_HASH_DIG], 1, 1, DAS_HASH_DIG);
      polyvec_copy(&pairbuf[DAS_HASH_DIG], cur, 1, 1, DAS_HASH_DIG);
    }
    polxvec_frompolyvec(pair, pairbuf, 1, 2*DAS_HASH_DIG, 1);
    polxvec_sprod_extension(u, aint_sv, pair);
    if(level+1 < nlevels){
      polxvec_decompose(cur, u, DAS_HASH_RANK, DAS_HASH_DCOUNT, DAS_HASH_DBASE);
    }
  }

  polxvec_init(diff, DAS_HASH_RANK, 0);
  polxvec_sub(diff, u, rt);
  match = polxvec_iszero(diff);

  polxvec_free(diff);
  polxvec_free(u);
  polxvec_free(leafv);
  polxvec_free(pair);

  return match;
}

/* absorbs one comcnst's public data (which key, offsets/lengths, phi, b)
   into the running hash - same idea as py_append_constraint, generalized
   from rank 1 to comcnst's rank. */
static void das_hash_cnst_absorb(
  shake128incctx *shakectx,
  uint8_t hashbuf[POLZBYTES],
  polz tz[1],
  const comcnst cnst
)
{
  size_t i, j;
  /* key domain: 0 = comkey, 1 = das_key */
  const uint8_t keydom = (comcnst_key(cnst) == das_key) ? 1 : 0;

  shake128_inc_absorb(shakectx, &keydom, 1);
  for(i=0;i<cnst->ncom;i++){
    shake128_inc_absorb(shakectx, (const uint8_t *) &cnst->comk_off[i], sizeof(size_t));
    shake128_inc_absorb(shakectx, (const uint8_t *) &cnst->comw_off[i], sizeof(size_t));
    shake128_inc_absorb(shakectx, (const uint8_t *) &cnst->comw_len[i], sizeof(size_t));
  }
  for(i=0;i<cnst->nphi;i++){
    shake128_inc_absorb(shakectx, (const uint8_t *) &cnst->phiw_off[i], sizeof(size_t));
    for(j=0;j<cnst->phi[i]->len;j++){
      polzvec_frompolxvec(tz, cnst->phi[i], j, 1, 1);
      polz_bitpack(hashbuf, tz[0]);
      shake128_inc_absorb(shakectx, hashbuf, POLZBYTES);
    }
  }
  for(j=0;j<cnst->rank;j++){
    polzvec_frompolxvec(tz, cnst->b, j, 1, 1);
    polz_bitpack(hashbuf, tz[0]);
    shake128_inc_absorb(shakectx, hashbuf, POLZBYTES);
  }
}

void das_append_hash_cnst(
  statement st,
  size_t kg,
  size_t o0,
  size_t o1,
  size_t n_leaves,
  const polxvec rt
)
{
  size_t nlevels, level, i, pos, t;
  comcnst *cnst;
  polz tz[1];
  __attribute__((aligned(16))) uint8_t hashbuf[POLZBYTES];
  shake128incctx shakectx;

  nlevels = das_tree_nlevels(n_leaves);

  shake128_inc_init(&shakectx);
  shake128_inc_absorb(&shakectx, st->h, 16);

  /* leaves: A_0 * w_i - G*s_i = 0 */
  for(i=0;i<n_leaves;i++){
    cnst = &st->rqcnst->com[st->rqcnst->ncom];
    st->rqcnst->ncom++;
    st->rqcnst->com_nchal += DAS_HASH_RANK;

    comcnst_init(*cnst, DAS_HASH_RANK, 1, 1, 1);
    (*cnst)->key = das_key;
    (*cnst)->comk_off[0] = o0;
    (*cnst)->comw_off[0] = i*kg;
    (*cnst)->comw_len[0] = kg;
    (*cnst)->scalar[0] = 1;
    (*cnst)->phiw_off[0] = das_tree_digest_off(n_leaves, kg, 0, i);
    polxvec_init((*cnst)->phi[0], DAS_HASH_DCOUNT, 1);
    for(t=0;t<DAS_HASH_DCOUNT;t++){
      polxvec_monomial((*cnst)->phi[0], t, 0, -(int64_t) (1ULL<<(DAS_HASH_DBASE*t)));
    }
    polxvec_setzero((*cnst)->b, 0, 1, DAS_HASH_RANK);

    das_hash_cnst_absorb(&shakectx, hashbuf, tz, *cnst);
  }

  /* internal (non-root) nodes: A_int * [child_L; child_R] - G*s = 0 */
  for(level=1; level<nlevels; level++){
    size_t levelsize = n_leaves >> level;
    for(pos=0; pos<levelsize; pos++){
      cnst = &st->rqcnst->com[st->rqcnst->ncom];
      st->rqcnst->ncom++;
      st->rqcnst->com_nchal += DAS_HASH_RANK;

      comcnst_init(*cnst, DAS_HASH_RANK, 2, 1, 1);
      (*cnst)->key = das_key;
      (*cnst)->comk_off[0] = o1;
      (*cnst)->comw_off[0] = das_tree_digest_off(n_leaves, kg, level-1, 2*pos);
      (*cnst)->comw_len[0] = DAS_HASH_DIG;
      (*cnst)->scalar[0] = 1;
      (*cnst)->comk_off[1] = o1 + DAS_HASH_DIG;
      (*cnst)->comw_off[1] = das_tree_digest_off(n_leaves, kg, level-1, 2*pos+1);
      (*cnst)->comw_len[1] = DAS_HASH_DIG;
      (*cnst)->scalar[1] = 1;
      (*cnst)->phiw_off[0] = das_tree_digest_off(n_leaves, kg, level, pos);
      polxvec_init((*cnst)->phi[0], DAS_HASH_DCOUNT, 1);
      for(t=0;t<DAS_HASH_DCOUNT;t++){
        polxvec_monomial((*cnst)->phi[0], t, 0, -(int64_t) (1ULL<<(DAS_HASH_DBASE*t)));
      }
      polxvec_setzero((*cnst)->b, 0, 1, DAS_HASH_RANK);

      das_hash_cnst_absorb(&shakectx, hashbuf, tz, *cnst);
    }
  }

  /* root: A_int * [child_L; child_R] = rt */
  {
    cnst = &st->rqcnst->com[st->rqcnst->ncom];
    st->rqcnst->ncom++;
    st->rqcnst->com_nchal += DAS_HASH_RANK;

    comcnst_init(*cnst, DAS_HASH_RANK, 2, 0, 0);
    (*cnst)->key = das_key;
    (*cnst)->comk_off[0] = o1;
    (*cnst)->comw_off[0] = das_tree_digest_off(n_leaves, kg, nlevels-1, 0);
    (*cnst)->comw_len[0] = DAS_HASH_DIG;
    (*cnst)->scalar[0] = 1;
    (*cnst)->comk_off[1] = o1 + DAS_HASH_DIG;
    (*cnst)->comw_off[1] = das_tree_digest_off(n_leaves, kg, nlevels-1, 1);
    (*cnst)->comw_len[1] = DAS_HASH_DIG;
    (*cnst)->scalar[1] = 1;
    polxvec_copy((*cnst)->b, rt);

    das_hash_cnst_absorb(&shakectx, hashbuf, tz, *cnst);
  }

  shake128_inc_finalize(&shakectx);
  shake128_inc_squeeze(st->h, 16, &shakectx);
}

/* Leaf commitment (see das.h). */

static const uint8_t das_wcom_tag[8] = {'D','A','S','-','w','c','o','m'};

/* poly offset (into the flattened witness) of the leaf commitment's first
   inner-digit vector t^_0; the n_leaves vectors t^_i follow contiguously */
static size_t das_wcom_off(size_t n_leaves, size_t kg){
  return n_leaves*kg + (2*n_leaves-2)*DAS_HASH_DIG;
}

void das_wcom_build(
  witness wt,
  size_t kg,
  size_t ow,
  size_t ob,
  size_t n_leaves,
  polxvec u
)
{
  size_t i;
  /* aw_sv/bw_sv are views into comkey, never freed */
  polxvec aw_sv, bw_sv, t, w_sv, that;

  polxvec_init_subvec2(aw_sv, comkey, ow, 1, comkey->len - ow);
  polxvec_init(t, DAS_HASH_RANK, 1);
  polxvec_init(w_sv, kg, 1);

  /* inner: t^_i = G^{-1}(A_w * leaf_i) */
  for(i=0;i<n_leaves;i++){
    polxvec_frompolyvec(w_sv, wt->s[i], 1, kg, 1);
    polxvec_sprod_extension(t, aw_sv, w_sv);
    polxvec_decompose(wt->s[DAS_WCOM_IDX(n_leaves) + i], t,
                      DAS_HASH_RANK, DAS_HASH_DCOUNT, DAS_HASH_DBASE);
  }
  polxvec_free(w_sv);
  polxvec_free(t);

  /* middle: u = B_w * [t^_0 | ... | t^_{n-1}] (contiguous in the witness) */
  polxvec_init_subvec2(bw_sv, comkey, ob, 1, comkey->len - ob);
  polxvec_init(that, n_leaves*DAS_HASH_DIG, 1);
  polxvec_frompolyvec(that, wt->s[DAS_WCOM_IDX(n_leaves)], 1,
                      n_leaves*DAS_HASH_DIG, 1);
  polxvec_sprod_extension(u, bw_sv, that);
  /* centred mod q: u is public, LOGQ bits per coefficient */
  polxvec_refresh(u);
  polxvec_free(that);
}

void das_append_wcom_cnst(
  statement st,
  size_t kg,
  size_t ow,
  size_t ob,
  size_t n_leaves,
  const polxvec u
)
{
  size_t i, t, off;
  comcnst *cnst;
  polz tz[1];
  __attribute__((aligned(16))) uint8_t hashbuf[POLZBYTES];
  shake128incctx shakectx;

  off = das_wcom_off(n_leaves, kg);

  shake128_inc_init(&shakectx);
  shake128_inc_absorb(&shakectx, das_wcom_tag, sizeof(das_wcom_tag));
  shake128_inc_absorb(&shakectx, st->h, 16);
  das_absorb_u64(&shakectx, n_leaves);
  das_absorb_u64(&shakectx, kg);
  das_absorb_u64(&shakectx, DAS_WCOM_RANK);

  /* inner: A_w * leaf_i - G*t^_i = 0 (comkey) */
  for(i=0;i<n_leaves;i++){
    cnst = &st->rqcnst->com[st->rqcnst->ncom];
    st->rqcnst->ncom++;
    st->rqcnst->com_nchal += DAS_HASH_RANK;

    comcnst_init(*cnst, DAS_HASH_RANK, 1, 1, 1);
    (*cnst)->comk_off[0] = ow;
    (*cnst)->comw_off[0] = i*kg;
    (*cnst)->comw_len[0] = kg;
    (*cnst)->scalar[0] = 1;
    (*cnst)->phiw_off[0] = off + i*DAS_HASH_DIG;
    polxvec_init((*cnst)->phi[0], DAS_HASH_DCOUNT, 1);
    for(t=0;t<DAS_HASH_DCOUNT;t++){
      polxvec_monomial((*cnst)->phi[0], t, 0, -(int64_t) (1ULL<<(DAS_HASH_DBASE*t)));
    }
    polxvec_setzero((*cnst)->b, 0, 1, DAS_HASH_RANK);

    das_hash_cnst_absorb(&shakectx, hashbuf, tz, *cnst);
  }

  /* middle: B_w * t^ = u (comkey) */
  cnst = &st->rqcnst->com[st->rqcnst->ncom];
  st->rqcnst->ncom++;
  st->rqcnst->com_nchal += DAS_WCOM_RANK;

  comcnst_init(*cnst, DAS_WCOM_RANK, 1, 0, 0);
  (*cnst)->comk_off[0] = ob;
  (*cnst)->comw_off[0] = off;
  (*cnst)->comw_len[0] = n_leaves*DAS_HASH_DIG;
  (*cnst)->scalar[0] = 1;
  polxvec_copy((*cnst)->b, u);

  das_hash_cnst_absorb(&shakectx, hashbuf, tz, *cnst);

  shake128_inc_finalize(&shakectx);
  shake128_inc_squeeze(st->h, 16, &shakectx);
}
