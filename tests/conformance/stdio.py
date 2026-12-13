"""Keep MCP stdin open until each JSON-RPC request receives its response."""
import json
import subprocess
import sys
import threading


def exchange(command, frames, **kwargs):
    # EOF starts bounded cancellation in the Go server. Wait for responses
    # before signalling EOF, even if a busy CI runner takes more than a second.
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, text=True, **kwargs) as proc:
        timer = threading.Timer(45, proc.kill)
        timer.start()
        try:
            replies = []
            for line in frames.splitlines():
                if not line:
                    continue
                request = json.loads(line)
                proc.stdin.write(line + "\n")
                proc.stdin.flush()
                if "id" in request:
                    response = proc.stdout.readline()
                    if not response or json.loads(response).get("id") != request["id"]:
                        raise RuntimeError("missing or mismatched MCP response")
                    replies.append(response)
            proc.stdin.close()
            if proc.wait(timeout=10) != 0:
                raise RuntimeError("MCP process failed")
            return "".join(replies)
        finally:
            timer.cancel()
            if proc.poll() is None:
                proc.kill()


if __name__ == "__main__":
    sys.stdout.write(exchange(sys.argv[1:], sys.stdin.read()))
