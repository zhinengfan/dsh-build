#!/bin/bash
# Host install lock. The mkdir guard serializes every lock mutation.
# A crash inside this short critical section leaves a guard: fail closed rather
# than attempt another check/delete protocol.
host_lock_try_acquire() {
  local path=$1 label=$2 pid status=0
  mkdir -p "$(dirname "$path")" || return 1
  if ! mkdir "${path}.guard" 2>/dev/null; then
    echo "ERROR: ${label} 锁 ${path} 正在变更或 guard 遗留——拒绝启动、未触碰共享状态。" >&2
    return 1
  fi
  if [ -e "$path" ] || [ -L "$path" ]; then
    pid="$(sed -n 's/^pid=//p' "$path" 2>/dev/null)"
    if ! [[ "$pid" =~ ^[1-9][0-9]*$ ]] || [ "$pid" -le 1 ]; then
      echo "ERROR: ${label} 锁 ${path} 的 pid 不完整——拒绝启动，需显式检查恢复。" >&2
      status=1
    elif kill -0 "$pid" 2>/dev/null; then
      echo "ERROR: 已有 ${label} 实例在跑（pid=${pid} 持有 ${path}）——拒绝启动、未触碰任何共享状态。 [CONTENDED]" >&2
      status=1
    else
      echo "INFO: 陈旧锁 ${path}（持锁 pid=${pid} 已不在），串行接管。" >&2
      rm -f "$path" || status=1
    fi
  fi
  if [ "$status" -eq 0 ]; then
    (set -o noclobber; printf 'pid=%s\nstarted=%s\n' "$$" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" > "$path") 2>/dev/null \
      && grep -q '^pid='"$$"'$' "$path" 2>/dev/null || status=1
  fi
  rmdir "${path}.guard" || status=1
  return "$status"
}

# Return 4 for a live holder and 1 for other failures.
host_lock_acquire() {
  local path=$1 label=$2
  local err status
  # A guard left in place (stale critical section) is a hard refusal, never a
  # contention: do not let the marker path reinterpret it.
  if [ -e "${path}.guard" ]; then
    echo "ERROR: ${label} 锁 ${path} 有 guard 遗留（或正被占用）——拒绝启动、需显式检查恢复。" >&2
    return 1
  fi
  err="$(host_lock_try_acquire "$path" "$label" 2>&1 >/dev/null)"
  status=$?
  if [ "$status" -eq 0 ]; then
    return 0
  fi
  if [[ "$err" == *'[CONTENDED]'* ]]; then
    printf '%s\n' "$err" >&2
    return 4
  fi
  # Stale-takeover removal failure, incomplete pid, unreadable pid line, or a
  # guard that raced in: fail closed immediately, never as contention.
  printf '%s\n' "$err" >&2
  return 1
}

host_lock_release() {
  local path=$1 status=0
  if ! mkdir "${path}.guard" 2>/dev/null; then
    # A contender can briefly own the guard. Leaving our dead-pid lock is safe:
    # the next acquisition reaps it under the same guard.
    echo "ERROR: 锁 ${path} 的 guard 在用，保留锁供下次串行恢复。" >&2
    return 1
  fi
  if grep -q '^pid='"$$"'$' "$path" 2>/dev/null; then
    rm -f "$path" || status=1
  fi
  rmdir "${path}.guard" || status=1
  return "$status"
}
