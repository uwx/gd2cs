# gd2cs

gd2cs converts Godot 4 projects from GDScript to C#. It writes the converted project to a new folder and leaves your original unchanged.

Godot 3 projects are not supported.

## Requirements

- Rust 1.90 or later, to build gd2cs
- Godot 4.7.2, .NET edition, to open the converted project
- .NET SDK 8.0 or later, to build the converted project

Converted projects use `Godot.NET.Sdk` 4.7.2 and target .NET 8.

## Install

From the gd2cs source folder, run:

```sh
cargo install --path .
```

## Convert a project

Pass the folder that contains `project.godot` and an output folder outside it:

```sh
gd2cs convert path/to/my-game -o path/to/my-game-cs
```

Then build the result:

```sh
cd path/to/my-game-cs
dotnet build
```

Open the output folder in the .NET edition of Godot and test the game. Read any warnings and errors from the conversion first. They are also saved to `gd2cs-report.json` in the output folder.

gd2cs does not copy `.godot`, `.git`, or folders that contain a `.gdignore` file.

You can also convert one script:

```sh
gd2cs convert player.gd -o converted
```

gd2cs cannot see your scenes in this mode, so it keeps the names of members that do not start with an underscore.

## Options

| Option | Effect |
| --- | --- |
| `--no-lower` | Keep all arrays and dictionaries as Godot collections |
| `--no-infer-types` | Leave untyped code untyped; also turns on `--no-lower` |
| `--rename-referenced` | Also rename members used by scenes and resources |
| `--int32` | Write `int` as C# `int` instead of `long` |
| `--force` | Write into a folder that is not empty |

### Types

gd2cs works out the types of untyped code from how your whole project uses each value, including function calls, signals, and nodes in your scenes.

`--no-infer-types` turns this off. Much of the untyped code then becomes `Variant` values and calls to helper functions, which is harder to read and slower.

### Integers

A GDScript `int` is 64-bit, so gd2cs writes it as C# `long`. Calls into the engine narrow it to `int` where Godot's C# API needs that. `--int32` writes `int` instead, which reads more naturally but truncates values beyond about 2.1 billion. Object instance IDs and hashes are larger than that, so do not use it if your code stores them.

### Collections

gd2cs replaces Godot arrays and dictionaries, including nested ones, with C# arrays, lists, dictionaries, or small generated types.

A collection stays a Godot collection if it may reach the engine or code that gd2cs cannot follow. A warning explains why.

`--no-lower` keeps them all as Godot collections. Code that uses many of them can then run several times slower than the original GDScript, because each access goes through the engine.

### Names

gd2cs renames members to C# style, such as `move_speed` to `MoveSpeed`. It keeps names that scenes, resources, strings, or untyped code refer to.

With `--rename-referenced`, it also renames members used by scenes and resources, and updates those files in the output. Names used by animation tracks or looked up while the game runs stay unchanged.

### Overwriting files

`--force` overwrites files with the same names in the output folder. It does not delete other files.

## Warnings and errors

| Code | Meaning |
| --- | --- |
| `GD2CS001` | A script could not be parsed |
| `GD2CS002` | A language feature has no translation |
| `GD2CS003` | A name or method has no translation |
| `GD2CS004` | A function signature was changed to work in C# |
| `GD2CS005` | A collection stayed a Godot collection |
| `GD2CS006` | A member kept its GDScript name |
| `GD2CS007` | A change to a packed array does not reach the caller |

Codes 001 to 003 are errors, except that 002 is a warning for a few export annotations C# only partly supports. The others are warnings.

A script with a parse error is copied without changes. For codes 002 and 003, gd2cs usually adds an `#error` line to the C# file so the build fails where you need to make a manual change.

The command exits with status 0 on success, 1 if the conversion has errors, and 2 if it cannot run or cannot read or write files. With status 1, gd2cs still writes the output.

## Limitations

- Some built-in methods, mainly typed collection and `Callable` queries and locale-aware string rules, are run through GDScript. They behave the same but are slower, so avoid them in code that runs every frame. They appear as `Rt.Gd` calls in the C# output.
- `Callable.create` works with objects only.
- C# frees objects such as resources some time after their last use, not immediately. Code that relies on a `WeakRef` or an instance ID becoming invalid at once behaves differently.
- Arrays and dictionaries that stay Godot collections are slower than in GDScript. If converted code is slow, check its `GD2CS005` warnings.
- Scripts that read your `.gd` files while running no longer find them.
- Testing covers small sample projects, Godot's Dodge the Creeps demo, and the PoiBuilder editor plugin with its test suite. A successful build does not guarantee that your game behaves as it did before, so test it thoroughly.

Keep your project under version control or keep a backup while you move to the C# version.

## License

gd2cs is under the [MIT license](LICENSE).

The C# code it generates is yours. You can use and distribute it, including the `Gd2CsRuntime.cs` helper file, without crediting gd2cs. See the [exception](LICENSE-EXCEPTION) for the exact terms.
