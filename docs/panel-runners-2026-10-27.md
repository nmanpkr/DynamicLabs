# Per-panel node runners

Advanced node programs expose Runner in Quality. Each panel saves its selection in `settings.runner`; old experiments default to Auto. Duplicating a panel copies its selection, and subsequent changes are independent. Source and generation-mode changes preserve the selection, as do Mandelbrot presets.

| Runner | Behavior |
| --- | --- |
| Auto | Reuse cached machine code, otherwise run the VM while JIT compilation proceeds. Short jobs may finish in the VM; larger jobs restart using compiled code. Compilation failure falls back to VM. |
| VM | Interpret FIR bytecode. Never request or execute JIT code, even when cached. |
| Native JIT | Reuse or synchronously compile machine code, then execute it. Compilation failure is an error. |

Built-in and Simple retain their native source/mapping paths. The selection travels with generation settings into background renders and exports, without a global atomic switch.

The last-result display reports the actual backend, graph-to-FIR compilation/cache lookup, JIT compilation/cache lookup, and CPU generator run time. Cached JIT compile time is zero. Auto compilation overlaps VM execution, so times are not additive. Its run time includes abandoned VM execution if switching. If the VM finishes before compilation, the display says compilation was pending at completion. Mapping, drawing, and GPU work are excluded. Timing metadata is attached to the produced dataset and is not persisted in experiments.

Compiled handles are retained through execution so concurrent panels cannot invalidate a run by evicting its JIT-cache entry. Numerical implementations, stream splitting, and instruction guards remain shared across runners.

Validation covers old/new panel serialization, independent panel selections, cold runners, and every existing native-generator equivalence case through all three runner choices. Row order, all floating-point bits, statuses, and triangles are compared against the VM; existing native comparisons also remain active.
