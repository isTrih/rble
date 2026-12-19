# Fluent Emoji

Rble displays Microsoft's [Fluent Emoji](https://github.com/microsoft/fluentui-emoji) in the 3D style.
Source artwork from [LobeHub](https://github.com/lobehub/fluent-emoji), package `@lobehub/fluent-emoji-3d@1.1.0`.
The MIT notices in [microsoft.txt](microsoft.txt) and [lobe.txt](lobe.txt) are also included in release notices.

Only the pack is needed to build Rble. To regenerate, create a temporary directory containing a private
package.json and use Bun to install the above package and `sharp@0.34.5`. From there run
`bun /path/to/clients/assets/fluent/build.mjs`. It downsamples the WebP images to 64 × 64 and indexes
the original Unicode sequences for binary search. No network request or system font installation is
needed by a client. Sequences without Fluent art fall back to OpenMoji or the system.
