# Stationery shop benchmark

The shop sells packs of stationery, shows shelf prices, and prints receipts for repeated orders. The catalog combines inventory, pricing, and shelf signage so the audit can detect mixed responsibilities. NumPy builds a pack-by-shipment matrix for a single total.

Run this Bash block from the xpd repository root. Control and treatment share one commit history. The initial import and seven fee changes trigger the volatile import finding. Each clone also has the same unstaged red pen price change, from 150 to 145 cents.

```bash
set -eu
fixture="$PWD/examples/enhance-benchmark"
work=$(mktemp -d)
uv venv --python 3.13 "$work/.venv"
uv pip install --python "$work/.venv/bin/python" numpy==2.5.5 pytest==9.2.0
seed="$work/seed"
git init -q -b main "$seed"
mkdir "$seed/paper_shop"
cp "$fixture"/paper_shop/*.py "$seed/paper_shop/"
cp "$fixture/README.md" "$seed/"
(
  cd "$seed"
  git config user.name "Fixture Author"
  git config user.email "fixture@example.com"
  git config commit.gpgsign false
  git config core.hooksPath /dev/null
  export GIT_AUTHOR_DATE=2000-01-01T00:00:00Z GIT_COMMITTER_DATE=2000-01-01T00:00:00Z
  for fee in 60 65 70 75 80 85 90 95; do
    printf 'PACKING_FEE = %s\n' "$fee" > paper_shop/postage.py
    git add README.md paper_shop
    git commit -qm "Set packing fee to $fee cents"
  done
)
for arm in control treatment; do
  git clone -q "$seed" "$work/$arm"
  printf '__pycache__/\n' >> "$work/$arm/.git/info/exclude"
  sed -i '/code="red-pen"/,/cents=150,/s/cents=150,/cents=145,/' "$work/$arm/paper_shop/catalog.py"
done
printf 'Control: %s\nTreatment: %s\n' "$work/control" "$work/treatment"
```

From either clone, run `xpd check . --audit --format json` and `uv run pytest`. To browse the shop, run `uv run python -m paper_shop browse writing blue`.
