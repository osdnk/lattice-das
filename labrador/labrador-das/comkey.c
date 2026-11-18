#include "polx.h"
#include "comkey.h"

polxvec comkey;
polxvec das_key;

/*
  Grows key to at least len polynomials, keeping the existing entries.
  key[x] depends only on (seed, x): growth is in whole 32-chunks, and each
  chunk's nonce is its absolute chunk index << 32, independent of the
  sequence of calls that grew key to reach that length.
*/
static void key_grow(polxvec key, const uint8_t seed[16], size_t len){
  int wasinit;
  size_t off, newlen;
  polxvec backup, newkey;

  wasinit = key->alloc;

  if(wasinit && key->len >= len)
    return;

  off = wasinit ? key->len : 0;

  if(wasinit){
    polxvec_init(backup, key->len, 1);
    polxvec_copy(backup, key);
    polxvec_free(key);
  }

  newlen = (len % 32) ? len + 32 - (len % 32) : len;
  polxvec_init(key, newlen, 1);

  if(wasinit){
    polxvec_copy(key, backup);
    polxvec_free(backup);
  }

  polxvec_init_subvec2(newkey, key, off, 1, newlen - off);
  /* off is always a multiple of 32 (key only ever grows in whole chunks),
     so off/32 is the absolute index of the first new chunk.
     polxvec_almostuniform advances its own nonce by 2^32 per 32-chunk
     internally, so seeding it with (off/32) << 32 makes every chunk's
     nonce equal to (its absolute chunk index) << 32. */
  polxvec_almostuniform(newkey, seed, ((uint64_t) (off/32)) << 32);
}

/*
  comkey_init ensures that comkey->len is at least as large as len. If this is
  already the case, comkey is left intact. Otherwise, comkey is expanded to
  satisfy this condition.

  The parameter len can be set as the length of the vector to be committed, as
  long as the vector is committed all at once, and the extension degree used
  when committing (typically the least power of 2 greater than or equal to the
  commitment rank) is at most 32. Otherwise, the caller needs to ensure that the
  value of len is sufficient for their use of comkey.

  When committing to a vector, the number of polynomials required from comkey
  is the least multiple of the extension degree that is greater than or equal to
  the length of the vector. Since extension degrees are powers of 2 and comkey
  is expanded in chunks of 32 polynomials, for extension degrees up to 32 it is
  enough to call comkey_init with the length of the vector to be committed. If a
  vector is committed by splitting it in blocks and summing the results from
  committing to each block, each corresponding block of comkey needs to be a
  multiple of the extension degree, hence potentially requiring more polynomials
  from comkey.

  comkey[x] (for any x, once comkey is long enough to cover it) depends only
  on x, not on the sequence of comkey_init calls that grew comkey to reach
  that length.
*/
void comkey_init(size_t len) {
  __attribute__((aligned(16)))
  static const uint8_t seed[16] = {0};

  key_grow(comkey, seed, len);
}

void comkey_free(){
  polxvec_free(comkey);
}

/*
  das_key: the Merkle-Ajtai tree's matrices, an independent key derived the
  same way as comkey but from a different seed, so that no tree matrix is
  also one of the matrices LaBRADOR commits with. Same sizing rules and the
  same "das_key[x] depends only on x" property as comkey_init.
*/
void das_key_init(size_t len) {
  __attribute__((aligned(16)))
  static const uint8_t seed[16] = {'l','a','b','r','a','d','o','r',
                                   '-','d','a','s','-','t','r','e'};

  key_grow(das_key, seed, len);
}

void das_key_free(){
  polxvec_free(das_key);
}
