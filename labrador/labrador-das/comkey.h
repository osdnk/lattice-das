#ifndef COMKEY_H
#define COMKEY_H

#include "polx.h"

/* LaBRADOR's commitment key. */
extern polxvec comkey;

void comkey_init(size_t len);
void comkey_free();

/* Independent key for the DAS Merkle-Ajtai tree (see comkey.c). */
extern polxvec das_key;

void das_key_init(size_t len);
void das_key_free();

#endif
