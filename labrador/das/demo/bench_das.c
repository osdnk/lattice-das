/*
  Benchmark of the full DAS pipeline at 38-152 MB: random data -> RS
  encode -> decompose leaves -> Merkle tree -> leaf commitment u ->
  openings for every leaf -> client sampling -> hash, leaf-commitment and
  parity constraints -> dch_pack_prove -> verifier statement from public
  data only (rt, u) -> dch_pack_verify.

  Each repetition runs in its own forked child (crash isolation, per-run
  peak RSS, fresh heap), pinned to one CPU. Buffers a timed stage writes
  are pre-faulted first; allocations inside the library are not, and the
  prover's heap is trimmed before the verifier runs, so both sides pay
  first-touch page faults as a separate cold process would. Each client
  samples n_paths leaves uniformly without replacement and checks them
  using its own downloaded columns.

  Throughput model (sequential builder -> first verifier, as in the LeanDA
  post, ethresear.ch/t/25642 Sec 5); times in ms, bandwidths in Mbps:

    T_witness          = encode + decompose + tree + wcom
    T_statement        = hashcnst + wcomcnst + parity + params
    T_builder_compute  = T_witness + T_statement + prove + allpaths
    T_upload           = 8 (D_codeword + D_commit + D_proof + D_paths) / B_up
    T_builder          = T_builder_compute + T_upload
    T_verify_paths     = samp_decomp + verifypaths
    T_verifier_compute = vstmt + T_verify_paths + verify
    T_download         = 8 (D_commit + D_proof + D_sampled) / B_down
    T_verifier         = T_verifier_compute + T_download
    throughput         = D_payload / (T_builder + T_verifier)

  Wire sizes: LOGQ bits per codeword symbol; a sibling digest is
  DAS_HASH_DIG polys at DAS_HASH_DBASE bits/coefficient. D_commit is the
  root rt (DAS_HASH_RANK polys) and the leaf commitment u (DAS_WCOM_RANK
  polys), LOGQ bits/coefficient. D_proof is
  dch_pack_params_gen's estimate (pibits/8); there is no proof serializer.
*/
#define _GNU_SOURCE
#include <sched.h>
#include <stddef.h>
#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>

/* glibc's, declared here because labrador-das's malloc.h shadows
   <malloc.h> on the include path */
int malloc_trim(size_t pad);

#include "das_setup.h"
#include "build_info.h"

static double now_ms(void){
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return ts.tv_sec*1000.0 + ts.tv_nsec/1e6;
}

/* Touches every page of p[0..n) so a timed stage doesn't pay page faults. */
static void prefault_u64(uint64_t *p, size_t n){
  size_t i, stride = 4096/sizeof(*p);
  for(i=0;i<n;i+=stride) p[i] = 0;
  if(n) p[n-1] = 0;
}

typedef struct {
  const char *label;
  size_t n_leaves, g;
  size_t n_paths; /* samples per client: scripts/sampling.py's Q */
} bench_cfg;

typedef enum {
  ST_OK = 0,
  ST_ENCODE_FAILED,
  ST_LEAF_DECODE_MISMATCH,
  ST_PATH_VERIFY_FAILED,
  ST_PARITY_WEIGHTS_FAILED,
  ST_PARAMS_FAILED,
  ST_STMT_HASH_MISMATCH,
  ST_PARAMS_MISMATCH,
  ST_VERIFY_FAILED,
  ST_CRASHED  /* child didn't exit(0) with a full row - set by the parent */
} bench_status;

static const char *status_name(bench_status s){
  switch(s){
    case ST_OK:                    return "OK";
    case ST_ENCODE_FAILED:         return "ENCODE_FAILED";
    case ST_LEAF_DECODE_MISMATCH:  return "LEAF_DECODE_MISMATCH";
    case ST_PATH_VERIFY_FAILED:    return "PATH_VERIFY_FAILED";
    case ST_PARITY_WEIGHTS_FAILED: return "PARITY_WEIGHTS_FAILED";
    case ST_PARAMS_FAILED:         return "PARAMS_FAILED";
    case ST_STMT_HASH_MISMATCH:    return "STMT_HASH_MISMATCH";
    case ST_PARAMS_MISMATCH:       return "PARAMS_MISMATCH";
    case ST_VERIFY_FAILED:         return "VERIFY_FAILED";
    case ST_CRASHED:               return "CRASHED";
  }
  return "?";
}

enum {
  F_ENCODE, F_DECOMPOSE, F_TREE, F_ALLPATHS, F_SAMPDECOMP, F_VERIFYPATHS,
  F_HASHCNST, F_PARITY, F_PARAMS, F_PROVE, F_VSTMT, F_VERIFY,
  F_WCOM, F_WCOMCNST, NFIELDS
};
static const char *field_name[NFIELDS] = {
  "encode_ms", "decompose_ms", "tree_ms", "allpaths_ms", "samp_decomp_ms",
  "verifypaths_ms", "hashcnst_ms", "parity_ms", "params_ms", "prove_ms",
  "vstmt_ms", "verify_ms", "wcom_ms", "wcomcnst_ms"
};

typedef struct {
  double t[NFIELDS];
  size_t n_leaves, g, n_paths;
  size_t m;           /* RS dimension, n_leaves/2 */
  size_t wit_polys, pibits;
  /* wire sizes in bytes; d_proof is 0 unless params_gen succeeded */
  size_t d_payload, d_codeword, d_commit, d_proof, d_paths, d_sampled;
  long peak_rss_kb;   /* set by the parent, from wait4 */
  bench_status status;
} bench_row;

/* log2(n_leaves): sibling digests per opening path. */
static size_t nlevels_of(size_t n_leaves){
  size_t nlevels = 0, tt = n_leaves;
  while(tt > 1){ nlevels++; tt >>= 1; }
  return nlevels;
}

/* Wire sizes for one config; d_proof is filled in once pibits is known. */
static void fill_sizes(bench_row *out, size_t n_leaves, size_t g, size_t n_paths){
  size_t rows = g*N, m = n_leaves/2, nlevels = nlevels_of(n_leaves);
  size_t digest_bytes = DAS_HASH_DIG*N*DAS_HASH_DBASE/8;
  size_t commit_bytes = (DAS_HASH_RANK + DAS_WCOM_RANK)*N*LOGQ/8;

  out->d_payload  = rows*m*LOGQ/8;
  out->d_codeword = rows*n_leaves*LOGQ/8;
  out->d_commit   = commit_bytes;
  out->d_proof    = 0;
  out->d_paths    = n_leaves*nlevels*digest_bytes;
  out->d_sampled  = n_paths*(N*g*LOGQ/8 + nlevels*digest_bytes);
}

/* One repetition of cfg, run in a forked child. Fills *out except peak_rss_kb. */
static void run_config(const bench_cfg *cfg, size_t ci, bench_row *out)
{
  const uint64_t Q = PS_Q;
  const size_t DK = DAS_SETUP_DK, DB = DAS_SETUP_DB;
  const size_t O1 = DAS_SETUP_O1, O0 = DAS_SETUP_O0;
  size_t n_leaves = cfg->n_leaves, g = cfg->g;
  size_t kg = DK*g, rows = g*N, m = n_leaves/2;
  size_t nvec = DAS_SETUP_NVEC(n_leaves);
  size_t i;
  uint64_t *data, *C;
  double t0, t1;
  int verified = 0, params_ok, parity_ok, encode_ok, leaf_mismatch = 0;
  int proven = 0, parity_ok_v = 0, params_ok_v = 0, stmt_hash_ok = 0;
  int path_failed = 0;
  size_t pibits_v = 0;
  uint64_t state = 12345 + ci;
  /* sampling stream, independent of the data seed */
  uint64_t samp_state = 0x5A5A5A5AUL + ci;
  uint8_t saved_h[16];
  witness wt;
  statement ist;
  polxvec rt, u;
  polx rho, gamma;
  dch_pack_proof pi;
  dch_pack_params pp;

  memset(out, 0, sizeof(*out));
  out->n_leaves = n_leaves;
  out->g = g;
  out->m = m;
  out->n_paths = cfg->n_paths;
  fill_sizes(out, n_leaves, g, cfg->n_paths);

  data = _malloc(rows*m*sizeof(uint64_t));
  for(i=0;i<rows*m;i++) data[i] = das_setup_splitmix64(&state) % Q;

  C = _malloc(rows*n_leaves*sizeof(uint64_t));
  prefault_u64(C, rows*n_leaves);
  t0 = now_ms();
  encode_ok = das_encode_table(C, data, rows, m, n_leaves) == 0;
  t1 = now_ms();
  out->t[F_ENCODE] = t1-t0;
  free(data);

  /* zeroes, and so pre-faults, the witness */
  das_setup_alloc(n_leaves, g, wt);

  t0 = now_ms();
  das_load_leaves(wt, C, n_leaves, n_leaves, DB, DK, g);
  t1 = now_ms();
  out->t[F_DECOMPOSE] = t1-t0;
  /* C stays alive for the client downloads below */

  polxvec_init(rt, DAS_HASH_RANK, 1);
  t0 = now_ms();
  das_tree_build(wt, kg, O0, O1, n_leaves, rt);
  t1 = now_ms();
  out->t[F_TREE] = t1-t0;

  /* leaf commitment, after the tree: the witness is final from here on */
  polxvec_init(u, DAS_WCOM_RANK, 1);
  t0 = now_ms();
  das_wcom_build(wt, kg, DAS_SETUP_OW, DAS_SETUP_OB, n_leaves, u);
  t1 = now_ms();
  out->t[F_WCOM] = t1-t0;

  /* the builder publishes an opening for every leaf */
  {
    size_t nlevels = nlevels_of(n_leaves);
    size_t path_polys = nlevels*DAS_HASH_DIG;
    poly *allpaths = _aligned_alloc(64, n_leaves*path_polys*sizeof(poly));

    prefault_u64((uint64_t *) allpaths, n_leaves*path_polys*sizeof(poly)/sizeof(uint64_t));

    t0 = now_ms();
    for(i=0;i<n_leaves;i++){
      das_tree_path(wt, n_leaves, i, &allpaths[i*path_polys]);
    }
    t1 = now_ms();
    out->t[F_ALLPATHS] = t1-t0;

    /* client session: n_paths leaves without replacement (untimed partial
       Fisher-Yates); the client decomposes its downloaded columns and
       verifies them against the published opening */
    {
      size_t nsample = cfg->n_paths;
      size_t *idx = _malloc(n_leaves*sizeof(size_t));
      size_t lens1[1];
      uint64_t *colbuf;
      witness wcli;
      int allmatch = 1;

      if(nsample > n_leaves){
        fprintf(stderr, "n_paths (%zu) exceeds n_leaves (%zu)\n", nsample, n_leaves);
        exit(1);
      }
      for(i=0;i<n_leaves;i++) idx[i] = i;
      for(i=0;i<nsample;i++){
        size_t j = i + das_setup_splitmix64(&samp_state) % (n_leaves-i);
        size_t tmp = idx[i]; idx[i] = idx[j]; idx[j] = tmp;
      }

      colbuf = _malloc(rows*sizeof(uint64_t));
      lens1[0] = kg;
      das_setup_alloc_witness(wcli, 1, lens1);

      for(i=0;i<nsample;i++){
        size_t leaf_idx = idx[i];

        das_setup_client_download(colbuf, C, n_leaves, leaf_idx, g); /* untimed */

        t0 = now_ms();
        das_setup_client_decompose(wcli, colbuf, g);
        t1 = now_ms();
        out->t[F_SAMPDECOMP] += t1-t0;

        if(memcmp(wcli->s[0], wt->s[leaf_idx], kg*sizeof(poly)) != 0){
          leaf_mismatch = 1;
        }

        t0 = now_ms();
        if(!das_tree_verify_path(wcli->s[0], kg, O0, O1, n_leaves, leaf_idx,
                                  &allpaths[leaf_idx*path_polys], rt)){
          allmatch = 0;
        }
        t1 = now_ms();
        out->t[F_VERIFYPATHS] += t1-t0;
      }
      witness_free(wcli);
      free(colbuf);
      free(idx);

      path_failed = !allmatch;
    }
    free(allpaths);
  }
  free(C);

  das_setup_init_statement(ist, n_leaves, g);

  t0 = now_ms();
  das_append_hash_cnst(ist, kg, O0, O1, n_leaves, rt);
  t1 = now_ms();
  out->t[F_HASHCNST] = t1-t0;
  t0 = now_ms();
  das_append_wcom_cnst(ist, kg, DAS_SETUP_OW, DAS_SETUP_OB, n_leaves, u);
  t1 = now_ms();
  out->t[F_WCOMCNST] = t1-t0;

  t0 = now_ms();
  das_derive_challenges(rho, gamma, ist->h);
  parity_ok = !das_append_parity(ist, n_leaves, g, m, DB, DK, rho, gamma);
  t1 = now_ms();
  out->t[F_PARITY] = t1-t0;

  params_ok = 0;
  if(parity_ok){
    t0 = now_ms();
    params_ok = !dch_pack_params_gen(pp, &out->pibits, ist, 0);
    t1 = now_ms();
    out->t[F_PARAMS] = t1-t0;
    out->d_proof = (out->pibits+7)/8;
  }

  if(params_ok){
    t0 = now_ms();
    dch_pack_prove(pi, ist, wt, pp);
    t1 = now_ms();
    out->t[F_PROVE] = t1-t0;
    proven = 1;
  }
  if(params_ok) dch_pack_params_free(pp); /* the verifier derives its own below */

  out->wit_polys = 0;
  for(i=0;i<nvec;i++) out->wit_polys += wt->n[i];

  /* The verifier sees only rt, u, the config and pi (which owns its data).
     The prover's transcript hash is kept to cross-check it. */
  memcpy(saved_h, ist->h, 16);
  statement_free(ist);
  witness_free(wt);
  /* return the freed heap to the kernel, so the verifier starts cold
     instead of reusing the prover's already-faulted pages */
  malloc_trim(0);

  /* verifier: statement and params from public data (vstmt_ms covers both) */
  if(proven){
    das_setup_cfg vcfg;
    statement vst;
    dch_pack_params pp_v;

    vcfg.n_leaves = n_leaves;
    vcfg.g = g;

    t0 = now_ms();
    parity_ok_v = !das_setup_build_verifier_stmt(vst, &vcfg, rt, u);
    params_ok_v = parity_ok_v && !dch_pack_params_gen(pp_v, &pibits_v, vst, 0);
    t1 = now_ms();
    out->t[F_VSTMT] = t1-t0;

    stmt_hash_ok = parity_ok_v && memcmp(vst->h, saved_h, 16) == 0;

    if(params_ok_v && stmt_hash_ok){
      t0 = now_ms();
      verified = dch_pack_verify(vst, pp_v, pi);
      t1 = now_ms();
      out->t[F_VERIFY] = t1-t0;
    }

    if(params_ok_v) dch_pack_params_free(pp_v);
    statement_free(vst);
    dch_pack_proof_free(pi);
  }

  polxvec_free(rt);
  polxvec_free(u);

  {
    int parity_failed = !parity_ok || (proven && !parity_ok_v);
    int params_failed = !params_ok || (proven && !params_ok_v);

    out->status =
      !encode_ok           ? ST_ENCODE_FAILED :
      leaf_mismatch        ? ST_LEAF_DECODE_MISMATCH :
      path_failed          ? ST_PATH_VERIFY_FAILED :
      parity_failed        ? ST_PARITY_WEIGHTS_FAILED :
      params_failed        ? ST_PARAMS_FAILED :
      (proven && !stmt_hash_ok)        ? ST_STMT_HASH_MISMATCH :
      (proven && pibits_v != out->pibits) ? ST_PARAMS_MISMATCH :
      verified              ? ST_OK : ST_VERIFY_FAILED;
  }
}

/* Runs run_config in a forked child and collects its row (ST_CRASHED if
   it didn't finish) and peak RSS. das_init/das_setup_init_keys must have
   run in the parent; nothing is threaded across the fork. */
static void run_once(const bench_cfg *cfg, size_t ci, bench_row *out)
{
  int pfd[2];
  pid_t pid;

  if(pipe(pfd) != 0){
    perror("pipe");
    exit(1);
  }

  pid = fork();
  if(pid < 0){
    perror("fork");
    exit(1);
  }

  if(pid == 0){
    bench_row row;
    close(pfd[0]);
    run_config(cfg, ci, &row);
    if(write(pfd[1], &row, sizeof(row)) != (ssize_t) sizeof(row)) _exit(1);
    close(pfd[1]);
    _exit(0);
  }

  close(pfd[1]);
  {
    bench_row row;
    ssize_t nread = read(pfd[0], &row, sizeof(row));
    int wstatus;
    struct rusage ru;

    close(pfd[0]);
    wait4(pid, &wstatus, 0, &ru);

    if(nread == (ssize_t) sizeof(row) && WIFEXITED(wstatus) && WEXITSTATUS(wstatus) == 0){
      *out = row;
    }
    else{
      memset(out, 0, sizeof(*out));
      out->n_leaves = cfg->n_leaves;
      out->g = cfg->g;
      out->m = cfg->n_leaves/2;
      out->n_paths = cfg->n_paths;
      out->status = ST_CRASHED;
    }
    out->peak_rss_kb = ru.ru_maxrss;
  }
}

static int cmp_double(const void *a, const void *b){
  double da = *(const double *) a, db = *(const double *) b;
  return (da > db) - (da < db);
}

/* Sorts v in place (n doubles) and returns the median. */
static double median_inplace(double *v, size_t n){
  if(n == 0) return 0.0;
  qsort(v, n, sizeof(double), cmp_double);
  return (n % 2) ? v[n/2] : (v[n/2-1] + v[n/2]) / 2.0;
}

/* Pins the process (and its children) to its first allowed CPU. Returns
   that CPU, or -1 if pinning failed (not fatal). */
static int pin_single_cpu(void){
  cpu_set_t mask;
  int cpu;

  if(sched_getaffinity(0, sizeof(mask), &mask) != 0){
    perror("sched_getaffinity");
    return -1;
  }
  for(cpu=0; cpu<CPU_SETSIZE; cpu++){
    if(CPU_ISSET(cpu, &mask)){
      cpu_set_t one;
      CPU_ZERO(&one);
      CPU_SET(cpu, &one);
      if(sched_setaffinity(0, sizeof(one), &one) != 0){
        perror("sched_setaffinity");
        return -1;
      }
      return cpu;
    }
  }
  return -1;
}

/* ---- Full DAS throughput model (file header) ---- */

typedef struct {
  double t_encode, t_decompose, t_merkle, t_wcom, t_witness;
  double t_hashcnst, t_wcomcnst, t_parity, t_params, t_statement;
  double t_prove, t_compute_path, t_builder_compute, t_upload, t_builder;
  double t_vstmt, t_samp_decomp, t_path_check, t_verify_paths, t_verify_proof;
  double t_verifier_compute, t_download, t_verifier;
  double t_total, mibs;
} tput_row;

/* Median of the double at byte offset off (offsetof(tput_row, ...)) over
   t[0..n), using scratch (n doubles). */
static double tput_median(const tput_row *t, size_t n, size_t off, double *scratch){
  size_t u;
  for(u=0;u<n;u++) scratch[u] = *(const double *)((const char *)&t[u] + off);
  return median_inplace(scratch, n);
}

/* A config's status across its reps repetitions: "OK", or the first
   non-OK status and how many of them were not OK. */
static void cfg_status(const bench_row *rows, size_t reps, char *buf, size_t len){
  size_t r, nbad = 0;
  bench_status first_bad = ST_OK;
  for(r=0;r<reps;r++){
    if(rows[r].status == ST_OK) continue;
    if(nbad++ == 0) first_bad = rows[r].status;
  }
  if(nbad == 0) snprintf(buf, len, "OK");
  else snprintf(buf, len, "%s (%zu/%zu)", status_name(first_bad), nbad, reps);
}

/* Formats a duration in ms as "x.xx s" from 1 s up, else "x.xx ms". */
static void fmt_ms(double ms, char *buf, size_t len){
  if(ms >= 1000.0) snprintf(buf, len, "%.2f s", ms / 1000.0);
  else snprintf(buf, len, "%.2f ms", ms);
}

/* Throughput terms of one row at the given bandwidths (file header). */
static void compute_tput(const bench_row *row, double bup_mbps, double bdown_mbps, tput_row *out){
  double upload_bits = 8.0 * (double)(row->d_codeword + row->d_commit + row->d_proof + row->d_paths);
  double download_bits = 8.0 * (double)(row->d_commit + row->d_proof + row->d_sampled);

  out->t_encode = row->t[F_ENCODE];
  out->t_decompose = row->t[F_DECOMPOSE];
  out->t_merkle = row->t[F_TREE];
  out->t_wcom = row->t[F_WCOM];
  out->t_witness = out->t_encode + out->t_decompose + out->t_merkle + out->t_wcom;
  out->t_hashcnst = row->t[F_HASHCNST];
  out->t_wcomcnst = row->t[F_WCOMCNST];
  out->t_parity = row->t[F_PARITY];
  out->t_params = row->t[F_PARAMS];
  out->t_statement = out->t_hashcnst + out->t_wcomcnst + out->t_parity + out->t_params;
  out->t_prove = row->t[F_PROVE];
  out->t_compute_path = row->t[F_ALLPATHS];
  out->t_builder_compute = out->t_witness + out->t_statement + out->t_prove + out->t_compute_path;
  out->t_upload = upload_bits / (bup_mbps * 1000.0); /* bits / (Mbps*1e6) * 1000 = ms */
  out->t_builder = out->t_builder_compute + out->t_upload;

  out->t_vstmt = row->t[F_VSTMT];
  out->t_samp_decomp = row->t[F_SAMPDECOMP];
  out->t_path_check = row->t[F_VERIFYPATHS];
  out->t_verify_paths = out->t_samp_decomp + out->t_path_check;
  out->t_verify_proof = row->t[F_VERIFY];
  out->t_verifier_compute = out->t_vstmt + out->t_verify_paths + out->t_verify_proof;
  out->t_download = download_bits / (bdown_mbps * 1000.0);
  out->t_verifier = out->t_verifier_compute + out->t_download;

  out->t_total = out->t_builder + out->t_verifier;
  out->mibs = (out->t_total > 0.0) ?
    ((double) row->d_payload / 1048576.0) / (out->t_total / 1000.0) : 0.0;
}

/* ---- provenance ---- */

static void print_provenance(size_t reps, int warmup, size_t ncfg_run, int pinned_cpu,
                              const double *bw_up, size_t n_bup, double bw_down){
  time_t now = time(NULL);
  struct tm tmv;
  char datebuf[32];
  char cpu_model[256] = "unknown";
  char governor[64] = "unknown";
  char no_turbo[8] = "unknown";
  FILE *f;
  long ncpu = sysconf(_SC_NPROCESSORS_ONLN);

  gmtime_r(&now, &tmv);
  strftime(datebuf, sizeof(datebuf), "%Y-%m-%d %H:%M:%S UTC", &tmv);

  f = fopen("/proc/cpuinfo", "r");
  if(f){
    char line[512];
    while(fgets(line, sizeof(line), f)){
      if(!strncmp(line, "model name", 10)){
        char *colon = strchr(line, ':');
        if(colon){
          char *p = colon+1, *nl;
          while(*p == ' ') p++;
          nl = strchr(p, '\n');
          if(nl) *nl = 0;
          snprintf(cpu_model, sizeof(cpu_model), "%s", p);
        }
        break;
      }
    }
    fclose(f);
  }

  f = fopen("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor", "r");
  if(f){
    if(fscanf(f, "%63s", governor) != 1) snprintf(governor, sizeof(governor), "unknown");
    fclose(f);
  }

  f = fopen("/sys/devices/system/cpu/intel_pstate/no_turbo", "r");
  if(f){
    if(fscanf(f, "%7s", no_turbo) != 1) snprintf(no_turbo, sizeof(no_turbo), "unknown");
    fclose(f);
  }

  printf("# bench_das provenance\n");
  printf("# date: %s\n", datebuf);
  printf("# cpu: %s (%ld online)\n", cpu_model, ncpu);
  printf("# cpufreq governor: %s, intel_pstate no_turbo: %s\n", governor, no_turbo);
  printf("# compiler: %s\n", __VERSION__);
  printf("# reps: %zu, warmup: %s, configs run: %zu\n", reps, warmup ? "yes" : "no", ncfg_run);
  if(pinned_cpu >= 0) printf("# threads: 1 (pinned to cpu%d)\n", pinned_cpu);
  else printf("# threads: 1 attempted, pinning failed - see stderr\n");
  {
    size_t bi;
    printf("# B_up (Mbps):");
    for(bi=0;bi<n_bup;bi++) printf(" %g", bw_up[bi]);
    printf(", B_down (Mbps): %g\n", bw_down);
  }
  printf("# data seed base: 12345+ci, sampling seed base: 0x5A5A5A5A+ci\n");
  printf("# build CFLAGS: %s\n", BUILD_CFLAGS);
  printf("# labrados: %s\n", BUILD_LABRADOS_DESCRIBE);
  printf("# demo source sha256: %s\n", BUILD_SRC_SHA256);
  printf("#\n");
  fflush(stdout);
}

/* Prints one config's section: status, peak RSS, then medians over OK
   reps of timings, sizes and per-B_up throughput. scratch, use and tbuf
   hold reps entries each. */
static void print_cfg_section(const bench_cfg *cfg, const bench_row *rows, size_t reps,
                              const double *bw_up, size_t n_bup, double bw_down,
                              double *scratch, size_t *use, tput_row *tbuf){
  size_t r, u, bi, nuse = 0, nok = 0;
  double rss_med;
  char statusbuf[64];
  const bench_row *row;

  /* peak RSS median skips crashed reps, unless all crashed */
  for(r=0;r<reps;r++) if(rows[r].status != ST_CRASHED) use[nuse++] = r;
  if(nuse == 0){ for(r=0;r<reps;r++) use[r] = r; nuse = reps; }
  for(u=0;u<nuse;u++) scratch[u] = (double) rows[use[u]].peak_rss_kb;
  rss_med = median_inplace(scratch, nuse);
  cfg_status(rows, reps, statusbuf, sizeof(statusbuf));

  printf("\n## %s, n_leaves = %zu (g = %zu, n_paths = %zu) - %s, %zu rep%s, peak RSS %.2f GiB\n\n",
         cfg->label, cfg->n_leaves, cfg->g, cfg->n_paths,
         statusbuf, reps, reps == 1 ? "" : "s", rss_med / 1048576.0); /* ru_maxrss is KiB */

  for(r=0;r<reps;r++) if(rows[r].status == ST_OK) use[nok++] = r;
  if(nok == 0){
    printf("No OK repetition: no timings, sizes or throughput.\n");
    return;
  }

  /* only the B_up-independent terms are read here, so any B_up does */
  for(u=0;u<nok;u++) compute_tput(&rows[use[u]], bw_up[0], bw_down, &tbuf[u]);
  {
    /* compute timings as a tree: a row's children are the rows below it
       with one more level of prefix */
    static const struct { const char *label; size_t off; int bold; } tree[] = {
      {"T_builder_compute",  offsetof(tput_row, t_builder_compute),  1},
      {"├ T_witness",        offsetof(tput_row, t_witness),          0},
      {"│ ├ T_encode",       offsetof(tput_row, t_encode),           0},
      {"│ ├ T_decompose",    offsetof(tput_row, t_decompose),        0},
      {"│ ├ T_merkle",       offsetof(tput_row, t_merkle),           0},
      {"│ └ T_wcom",         offsetof(tput_row, t_wcom),             0},
      {"├ T_statement",      offsetof(tput_row, t_statement),        0},
      {"│ ├ T_hashcnst",     offsetof(tput_row, t_hashcnst),         0},
      {"│ ├ T_wcomcnst",     offsetof(tput_row, t_wcomcnst),         0},
      {"│ ├ T_parity",       offsetof(tput_row, t_parity),           0},
      {"│ └ T_params",       offsetof(tput_row, t_params),           0},
      {"├ T_prove",          offsetof(tput_row, t_prove),            0},
      {"└ T_compute-path",   offsetof(tput_row, t_compute_path),     0},
      {"T_verifier_compute", offsetof(tput_row, t_verifier_compute), 1},
      {"├ T_vstmt",          offsetof(tput_row, t_vstmt),            0},
      {"├ T_verify-paths",   offsetof(tput_row, t_verify_paths),     0},
      {"│ ├ T_samp-decomp",  offsetof(tput_row, t_samp_decomp),      0},
      {"│ └ T_path-check",   offsetof(tput_row, t_path_check),       0},
      {"└ T_verify-proof",   offsetof(tput_row, t_verify_proof),     0},
    };
    size_t k;
    char buf[32];

    printf("| timing (median over OK reps) | |\n|---|---|\n");
    for(k=0;k<sizeof(tree)/sizeof(tree[0]);k++){
      fmt_ms(tput_median(tbuf, nok, tree[k].off, scratch), buf, sizeof(buf));
      if(tree[k].bold) printf("| **%s** | **%s** |\n", tree[k].label, buf);
      else printf("| %s | %s |\n", tree[k].label, buf);
    }
    fmt_ms(tput_median(tbuf, nok, offsetof(tput_row, t_download), scratch), buf, sizeof(buf));
    printf("| T_download (%g Mbps) | %s |\n", bw_down, buf);
    printf("\nEach row is its own median, so children need not sum exactly to their parent.\n");
  }

  /* sizes are the same for every OK rep */
  row = &rows[use[0]];
  printf("\n| size (wire) | |\n|---|---|\n");
  printf("| D_payload | %.2f MiB |\n",  (double) row->d_payload / 1048576.0);
  printf("| D_codeword | %.2f MiB |\n", (double) row->d_codeword / 1048576.0);
  printf("| D_commit | %zu B |\n",      row->d_commit);
  printf("| D_proof | %.2f KiB |\n",    (double) row->d_proof / 1024.0);
  printf("| D_paths | %.2f MiB |\n",    (double) row->d_paths / 1048576.0);
  printf("| D_sampled | %.2f KiB |\n",  (double) row->d_sampled / 1024.0);
  printf("| upload total | %.2f MiB |\n",
         (double)(row->d_codeword + row->d_commit + row->d_proof + row->d_paths) / 1048576.0);
  printf("| download total | %.2f KiB |\n",
         (double)(row->d_commit + row->d_proof + row->d_sampled) / 1024.0);

  printf("\n| B_up (Mbps) | T_upload | T_builder | T_verifier | T_total | throughput |\n"
         "|---|---|---|---|---|---|\n");
  for(bi=0; bi<n_bup; bi++){
    for(u=0;u<nok;u++) compute_tput(&rows[use[u]], bw_up[bi], bw_down, &tbuf[u]);
    printf("| %g | %.2f s | %.2f s | %.2f s | %.2f s | %.2f MiB/s |\n", bw_up[bi],
           tput_median(tbuf, nok, offsetof(tput_row, t_upload), scratch) / 1000.0,
           tput_median(tbuf, nok, offsetof(tput_row, t_builder), scratch) / 1000.0,
           tput_median(tbuf, nok, offsetof(tput_row, t_verifier), scratch) / 1000.0,
           tput_median(tbuf, nok, offsetof(tput_row, t_total), scratch) / 1000.0,
           tput_median(tbuf, nok, offsetof(tput_row, mibs), scratch));
  }
}

static void usage(const char *argv0){
  fprintf(stderr,
    "usage: %s [--reps N] [--no-warmup] [--config LABEL ...] [--raw FILE]\n"
    "           [--bup LIST] [--bdown MBPS]\n"
    "  --reps N        repetitions per config, each in its own fork (default 3)\n"
    "  --no-warmup     skip the discarded warm-up run of the first config\n"
    "  --config LABEL  only run configs with this label (repeatable; default: all)\n"
    "  --config LABEL/N  only run the LABEL shape with n_leaves = N\n"
    "  --raw FILE      write one CSV row per repetition to FILE\n"
    "  --bup LIST      comma-separated builder upload bandwidths, Mbps\n"
    "                  (10^6 bit/s; default 50,200), for the throughput results\n"
    "  --bdown MBPS    verifier download bandwidth, Mbps (default 50)\n",
    argv0);
}

int main(int argc, char **argv){
  /* Per size, three n_leaves chosen for throughput rather than client
     download, with g = leaf_fe/N ring elements per leaf and n_paths = Q from
     `python3 scripts/sampling.py --data_mb <size>`. Fewer, wider leaves
     mean a smaller upload, at the cost of a larger client download.
     Shapes sharing a label must be contiguous, with increasing n_leaves
     and the same data size n_leaves*g (checked below). */
  bench_cfg cfgs[] = {
    {"38 MB", 64, 1024, 10},
    {"38 MB", 128, 512, 10},
    {"38 MB", 256, 256, 11},
    {"76 MB", 128, 1024, 10},
    {"76 MB", 256, 512, 11},
    {"76 MB", 512, 256, 14},
    {"152 MB", 256, 1024, 11},
    {"152 MB", 512, 512, 14},
    {"152 MB", 1024, 256, 19},
  };
  size_t ncfg = sizeof(cfgs)/sizeof(cfgs[0]);
  size_t ci, r;
  size_t reps = 3;
  int warmup = 1;
  const char *raw_path = NULL;
  FILE *raw_f = NULL;
  int *selected;
  size_t ncfg_selected = 0;
  bench_row **rows; /* rows[ci] = array of `reps` rows, for selected ci only */
  double *scratch;
  size_t *use;
  tput_row *tbuf;
  double bw_up_default[] = {50.0, 200.0};
  double *bw_up = bw_up_default;
  size_t n_bup = sizeof(bw_up_default)/sizeof(bw_up_default[0]);
  int bw_up_allocated = 0;
  double bw_down = 50.0;
  int pinned_cpu;

  pinned_cpu = pin_single_cpu(); /* before any work; children inherit it */

  for(ci=1;ci<ncfg;ci++){
    size_t cj;
    if(!strcmp(cfgs[ci].label, cfgs[ci-1].label)){
      if(cfgs[ci].n_leaves <= cfgs[ci-1].n_leaves ||
         cfgs[ci].n_leaves*cfgs[ci].g != cfgs[ci-1].n_leaves*cfgs[ci-1].g){
        fprintf(stderr, "cfgs[]: \"%s\" shapes must have strictly increasing "
                "n_leaves and the same data size n_leaves*g\n", cfgs[ci].label);
        return 2;
      }
      continue;
    }
    for(cj=0;cj+1<ci;cj++){
      if(!strcmp(cfgs[ci].label, cfgs[cj].label)){
        fprintf(stderr, "cfgs[]: \"%s\" shapes must be contiguous\n", cfgs[ci].label);
        return 2;
      }
    }
  }

  selected = _malloc(ncfg*sizeof(int));
  for(ci=0;ci<ncfg;ci++) selected[ci] = 0;

  {
    int any_config_arg = 0;
    int ai;
    for(ai=1; ai<argc; ai++){
      if(!strcmp(argv[ai], "--reps") && ai+1<argc){
        reps = (size_t) strtoul(argv[++ai], NULL, 10);
        if(reps == 0){ fprintf(stderr, "--reps must be >= 1\n"); return 2; }
      }
      else if(!strcmp(argv[ai], "--no-warmup")){
        warmup = 0;
      }
      else if(!strcmp(argv[ai], "--config") && ai+1<argc){
        const char *arg = argv[++ai];
        const char *slash = strrchr(arg, '/');
        size_t label_len = slash ? (size_t)(slash - arg) : strlen(arg);
        size_t want_leaves = 0;
        int found = 0;
        any_config_arg = 1;
        if(slash){
          char *end;
          want_leaves = (size_t) strtoul(slash+1, &end, 10);
          if(*end != '\0' || want_leaves == 0){
            fprintf(stderr, "--config %s: bad n_leaves after '/'\n", arg);
            return 2;
          }
        }
        for(ci=0;ci<ncfg;ci++){
          if(strlen(cfgs[ci].label) == label_len &&
             !strncmp(cfgs[ci].label, arg, label_len) &&
             (!slash || cfgs[ci].n_leaves == want_leaves)){
            selected[ci] = 1; found = 1;
          }
        }
        if(!found){
          fprintf(stderr, "--config %s matches no config\n", arg);
          return 2;
        }
      }
      else if(!strcmp(argv[ai], "--raw") && ai+1<argc){
        raw_path = argv[++ai];
      }
      else if(!strcmp(argv[ai], "--bup") && ai+1<argc){
        const char *list = argv[++ai];
        size_t cap = 8, n = 0;
        double *tmp = _malloc(cap*sizeof(double));
        char *dup = strdup(list);
        char *tok = strtok(dup, ",");
        while(tok){
          char *end;
          double v = strtod(tok, &end);
          if(end == tok || *end != '\0' || !(v > 0.0)){
            fprintf(stderr, "--bup: bad bandwidth \"%s\" (need a positive number of Mbps)\n", tok);
            return 2;
          }
          if(n == cap){
            double *grown = realloc(tmp, 2*cap*sizeof(double));
            if(!grown){ perror("realloc"); return 1; }
            tmp = grown;
            cap *= 2;
          }
          tmp[n++] = v;
          tok = strtok(NULL, ",");
        }
        free(dup);
        if(n == 0){ fprintf(stderr, "--bup needs at least one value\n"); return 2; }
        if(bw_up_allocated) free(bw_up);
        bw_up = tmp;
        n_bup = n;
        bw_up_allocated = 1;
      }
      else if(!strcmp(argv[ai], "--bdown") && ai+1<argc){
        const char *arg = argv[++ai];
        char *end;
        bw_down = strtod(arg, &end);
        if(end == arg || *end != '\0' || !(bw_down > 0.0)){
          fprintf(stderr, "--bdown: bad bandwidth \"%s\" (need a positive number of Mbps)\n", arg);
          return 2;
        }
      }
      else if(!strcmp(argv[ai], "-h") || !strcmp(argv[ai], "--help")){
        usage(argv[0]);
        return 0;
      }
      else{
        fprintf(stderr, "unrecognised argument: %s\n", argv[ai]);
        usage(argv[0]);
        return 2;
      }
    }
    if(!any_config_arg) for(ci=0;ci<ncfg;ci++) selected[ci] = 1;
    for(ci=0;ci<ncfg;ci++) if(selected[ci]) ncfg_selected++;
  }

  if(raw_path){
    raw_f = fopen(raw_path, "w");
    if(!raw_f){ perror(raw_path); return 1; }
    fprintf(raw_f, "config,rep,n_leaves,g,m,n_paths");
    for(ci=0;ci<NFIELDS;ci++) fprintf(raw_f, ",%s", field_name[ci]);
    fprintf(raw_f, ",wit_polys,pibits,d_payload,d_codeword,d_commit,d_proof,d_paths,"
                   "d_sampled,peak_rss_kb,status\n");
  }

  das_init();
  {
    /* keys long enough for the largest selected config's g and n_leaves */
    size_t g_max = 0, n_max = 0;
    for(ci=0;ci<ncfg;ci++){
      if(!selected[ci]) continue;
      if(cfgs[ci].g > g_max) g_max = cfgs[ci].g;
      if(cfgs[ci].n_leaves > n_max) n_max = cfgs[ci].n_leaves;
    }
    das_setup_init_keys(g_max, n_max);
  }

  print_provenance(reps, warmup, ncfg_selected, pinned_cpu, bw_up, n_bup, bw_down);

  if(warmup){
    bench_row discard;
    for(ci=0;ci<ncfg;ci++){
      if(selected[ci]){ run_once(&cfgs[ci], ci, &discard); break; }
    }
  }

  rows = _malloc(ncfg*sizeof(bench_row *));
  for(ci=0;ci<ncfg;ci++) rows[ci] = selected[ci] ? _malloc(reps*sizeof(bench_row)) : NULL;
  /* report scratch, reps entries each */
  scratch = _malloc(reps*sizeof(double));
  use = _malloc(reps*sizeof(size_t));
  tbuf = _malloc(reps*sizeof(tput_row));

  /* rep-major, so thermal drift spreads over all configs; each section
     prints after its config's last rep */
  for(r=0; r<reps; r++){
    for(ci=0; ci<ncfg; ci++){
      if(!selected[ci]) continue;
      run_once(&cfgs[ci], ci, &rows[ci][r]);
      if(raw_f){
        size_t fi;
        fprintf(raw_f, "%s,%zu,%zu,%zu,%zu,%zu", cfgs[ci].label, r,
                rows[ci][r].n_leaves, rows[ci][r].g, rows[ci][r].m, rows[ci][r].n_paths);
        for(fi=0; fi<NFIELDS; fi++) fprintf(raw_f, ",%.3f", rows[ci][r].t[fi]);
        fprintf(raw_f, ",%zu,%zu,%zu,%zu,%zu,%zu,%zu,%zu,%ld,%s\n",
                rows[ci][r].wit_polys, rows[ci][r].pibits,
                rows[ci][r].d_payload, rows[ci][r].d_codeword, rows[ci][r].d_commit,
                rows[ci][r].d_proof, rows[ci][r].d_paths, rows[ci][r].d_sampled,
                rows[ci][r].peak_rss_kb, status_name(rows[ci][r].status));
        fflush(raw_f);
      }
      if(r == reps-1){
        print_cfg_section(&cfgs[ci], rows[ci], reps, bw_up, n_bup, bw_down, scratch, use, tbuf);
        fflush(stdout);
      }
    }
  }
  if(raw_f) fclose(raw_f);

  {
    /* summary: throughput per config and B_up */
    size_t bi;
    printf("\n## Summary (compute times, then Full DAS throughput in MiB/s per B_up; "
           "median over OK repetitions; B_down = %g Mbps)\n\n", bw_down);
    printf("| data | n_leaves | T_builder_compute | T_verifier_compute |");
    for(bi=0; bi<n_bup; bi++) printf(" %g Mbps |", bw_up[bi]);
    printf(" status |\n|---|---|---|---|");
    for(bi=0; bi<n_bup; bi++) printf("---|");
    printf("---|\n");
    for(ci=0; ci<ncfg; ci++){
      size_t nok = 0, u;
      char statusbuf[64];

      if(!selected[ci]) continue;
      for(r=0;r<reps;r++) if(rows[ci][r].status == ST_OK) use[nok++] = r;
      printf("| %s | %zu |", cfgs[ci].label, cfgs[ci].n_leaves);
      if(nok == 0) printf(" - | - |");
      else{
        /* compute times don't depend on B_up */
        for(u=0;u<nok;u++) compute_tput(&rows[ci][use[u]], bw_up[0], bw_down, &tbuf[u]);
        printf(" %.2f s |", tput_median(tbuf, nok, offsetof(tput_row, t_builder_compute), scratch) / 1000.0);
        printf(" %.2f s |", tput_median(tbuf, nok, offsetof(tput_row, t_verifier_compute), scratch) / 1000.0);
      }
      for(bi=0; bi<n_bup; bi++){
        if(nok == 0){ printf(" - |"); continue; }
        for(u=0;u<nok;u++) compute_tput(&rows[ci][use[u]], bw_up[bi], bw_down, &tbuf[u]);
        printf(" %.2f |", tput_median(tbuf, nok, offsetof(tput_row, mibs), scratch));
      }
      cfg_status(rows[ci], reps, statusbuf, sizeof(statusbuf));
      printf(" %s |\n", statusbuf);
    }
  }

  free(tbuf);
  free(use);
  free(scratch);

  for(ci=0;ci<ncfg;ci++) free(rows[ci]);
  free(rows);
  free(selected);
  if(bw_up_allocated) free(bw_up);
  das_key_free();
  comkey_free();
  return 0;
}
