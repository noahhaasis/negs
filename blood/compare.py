"""Medians and minima of compare.sh's output."""
import sys, statistics as st
rows, order = {}, []
for l in sys.stdin:
    p = l.split()
    if p and p[0] in ("rust", "blood"):
        if p[1] not in order: order.append(p[1])
        rows.setdefault((p[1], p[0]), []).extend(map(float, p[2:]))
    elif "load" in l: print(l.strip())
print(f"{'stage':18}{'rust med':>10}{'min':>8}{'blood med':>11}{'min':>8}{'ratio':>7}")
for n in order:
    r, b = rows.get((n, "rust")), rows.get((n, "blood"))
    f = lambda v: (f"{st.median(v):.1f}", f"{min(v):.1f}") if v else ("-", "-")
    print(f"{n:18}{f(r)[0]:>10}{f(r)[1]:>8}{f(b)[0]:>11}{f(b)[1]:>8}" + (f"{st.median(r)/st.median(b):7.2f}" if r and b else ""))
