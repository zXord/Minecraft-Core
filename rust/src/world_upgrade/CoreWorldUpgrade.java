import java.nio.file.Path;
import java.lang.reflect.Method;
import java.nio.file.Files;
import java.nio.file.StandardOpenOption;

// A minimal entry point into the installed server's own world layout fixer.
// Runs only with verified vanilla bundle entries in a private working directory.
// It never launches a server, loads mods, or receives the live world path.

public final class CoreWorldUpgrade {
    private static Class<?> type(String name) throws ClassNotFoundException {
        return Class.forName("net.minecraft." + name);
    }
    private static Object read(Object o, String field) throws Exception {
        return o.getClass().getMethod(field).invoke(o);
    }
    public static void main(String[] args) throws Exception {
        try {
            type("SharedConstants").getMethod("tryDetectVersion").invoke(null);
            var fixer = type("util.datafix.DataFixers").getMethod("getFileFixer").invoke(null);
            var needed = fixer.getClass().getMethod("requiresFileFixing", int.class);
            int original = Integer.parseInt(args[0]);
            boolean requires = (boolean) needed.invoke(fixer, original);
            if (args.length == 1) {
                Files.writeString(Path.of("plan"), Boolean.toString(requires), StandardOpenOption.CREATE_NEW);
                System.exit(0);
            }
            if (!requires) throw new IllegalStateException("Unexpected conversion");
            type("server.Bootstrap").getMethod("bootStrap").invoke(null);
            var storage = type("world.level.storage.LevelStorageSource");
            var source = storage.getMethod("createDefault", Path.class).invoke(null, Path.of("sandbox"));
            var open = storage.getMethod("validateAndCreateAccess", String.class);
            var dynamic = Class.forName("com.mojang.serialization.Dynamic");
            var version = type("nbt.NbtUtils").getMethod("getDataVersion", dynamic);
            try (var world = (AutoCloseable) open.invoke(source, args[1])) {
                if (!(boolean) read(world, "hasWorldData")) throw new IllegalStateException("Missing world");
                var before = read(world, "getUnfixedDataTagWithFallback");
                if ((int) version.invoke(null, before) != original) throw new IllegalStateException("Unexpected source");
                var summary = world.getClass().getMethod("fixAndGetSummaryFromTag", dynamic).invoke(world, before);
                if ((boolean)read(summary, "requiresManualConversion") || !(boolean)read(summary, "isCompatible"))
                    throw new IllegalStateException("Unsupported world");
                var progress = type("util.worldupdate.UpgradeProgress");
                Method fix = fixer.getClass().getMethod("fix", world.getClass(), dynamic, progress);
                fix.invoke(fixer, world, before, progress.getConstructor().newInstance());
            }
            try (var world = (AutoCloseable) open.invoke(source, args[1])) {
                var after = read(world, "getUnfixedDataTagWithFallback");
                int converted = (int) version.invoke(null, after);
                if (converted <= original || (boolean) needed.invoke(fixer, converted))
                    throw new IllegalStateException("Incomplete conversion");
                Files.writeString(Path.of("converted"), Integer.toString(converted), StandardOpenOption.CREATE_NEW);
            }
        } catch (Throwable error) {
            error.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }
}
