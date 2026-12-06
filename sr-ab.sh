M=crates/ardia-ui/src/settings/mod.rs
T=crates/ardia-ui/src/primitives/text_input.rs
cp $M /tmp/m.orig; cp $T /tmp/t.orig
run() {
  cargo test -p ardia-ui --lib --no-run > /tmp/build.out 2>&1 || { tail -30 /tmp/build.out; return; }
  bin=$(grep -o 'target/[^ )]*ardia_ui-[0-9a-f]*' /tmp/build.out | tail -1)
  for t in settings_used_again_after_coming_back undo_cannot_bring_back settings_brought_forward_after_being_left a_switch_flipped_mid_search the_passwords_search_clears_when opening_settings_to_a_pane_drops; do
    perl -e 'alarm 300; exec @ARGV' "$bin" "$t" > /tmp/o.out 2>&1
    echo "$t status $?"
    grep -E "panicked|test result" /tmp/o.out | head -3
  done
}
restore() { cp /tmp/m.orig $M; cp /tmp/t.orig $T; }
echo "== WITH FIX"; run
perl -0pi -e 's/if !\(held\.platform \|\| held\.control\) \{/if false {/' $M; echo "== NO KEYDOWN $(grep -c 'if false {' $M)"; run; restore
perl -0pi -e 's/if !\(held\.platform \|\| held\.control\) \{/if true {/' $M; echo "== NO MODIFIER FILTER $(grep -c 'if true {' $M)"; run; restore
perl -0pi -e 's/(fn drop_search\(&mut self, cx: &mut Context<Self>\) -> bool \{\n)(        self\.search\.update\(cx, \|input, cx\| input\.clear\(cx\)\);\n)(        if self\.query\.is_empty\(\) \{\n            return false;\n        \}\n)/$1$3$2/' $M; echo "== NO ALWAYS CLEAR"; grep -n -A4 "fn drop_search(&mut self" $M | head -6; run; restore
perl -0pi -e 's/(self\.set_text\("", false, cx\);)\n        self\.history\.clear\(\);/$1/' $T; echo "== NO HISTORY CLEAR"; run; restore
exit 0
