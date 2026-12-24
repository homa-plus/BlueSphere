// Copyright Hannes Thöne. Licensed under the Apache License, Version 2.0.
package dev.soulshale.extractor.golden.data;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import dev.soulshale.extractor.golden.ParityServer;
import java.lang.reflect.Field;
import java.lang.reflect.Modifier;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Collections;
import java.util.Comparator;
import java.util.List;
import java.util.TreeMap;
import java.util.TreeSet;
import java.util.jar.JarEntry;
import java.util.jar.JarFile;
import java.util.stream.Stream;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.EntitySpawnReason;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.entity.ai.goal.Goal;
import net.minecraft.world.entity.ai.goal.GoalSelector;
import net.minecraft.world.entity.ai.goal.WrappedGoal;

/**
 * {@code classes}: the simple name of every goal class. {@code mobs}: the goals and target goals
 * of every mob as its constructor leaves them, sorted, each as {@code "priority class"} (an
 * anonymous class counts as its nearest named superclass).
 */
public final class MobGoalsGoldens {
  private MobGoalsGoldens() {}

  public static JsonElement extract() throws Exception {
    Path dir = Files.createTempDirectory("soulshale-goals");
    ParityServer server =
        ParityServer.start(
            dir, 0, List.of(new ParityServer.Layer("minecraft:stone", 1)), "minecraft:plains");
    try {
      JsonObject root = new JsonObject();
      root.add("classes", array(classes()));
      TreeMap<String, JsonObject> mobs = new TreeMap<>();
      for (EntityType<?> type : BuiltInRegistries.ENTITY_TYPE) {
        if (type == net.minecraft.world.entity.EntityTypes.PLAYER) {
          continue;
        }
        Entity e = type.create(server.level(), EntitySpawnReason.COMMAND);
        if (e instanceof Mob mob) {
          JsonObject o = new JsonObject();
          o.add("goals", goals(mob, "goalSelector"));
          o.add("targets", goals(mob, "targetSelector"));
          mobs.put(BuiltInRegistries.ENTITY_TYPE.getKey(type).toString(), o);
        }
      }
      JsonObject all = new JsonObject();
      mobs.forEach(all::add);
      root.add("mobs", all);
      return root;
    } finally {
      server.shutdown();
      try (Stream<Path> paths = Files.walk(dir)) {
        for (Path p : paths.sorted(Comparator.reverseOrder()).toList()) {
          Files.deleteIfExists(p);
        }
      }
    }
  }

  private static JsonArray goals(Mob mob, String field) throws ReflectiveOperationException {
    Field f = Mob.class.getDeclaredField(field);
    f.setAccessible(true);
    List<String> out =
        ((GoalSelector) f.get(mob))
            .getAvailableGoals().stream()
                .map(g -> g.getPriority() + " " + name(g))
                .sorted()
                .toList();
    return array(out);
  }

  private static String name(WrappedGoal goal) {
    Class<?> c = goal.getGoal().getClass();
    while (c.isAnonymousClass()) {
      c = c.getSuperclass();
    }
    return c.getSimpleName();
  }

  private static JsonArray array(Iterable<String> names) {
    JsonArray a = new JsonArray();
    names.forEach(a::add);
    return a;
  }

  private static TreeSet<String> classes() throws Exception {
    Path jar = Path.of(Goal.class.getProtectionDomain().getCodeSource().getLocation().toURI());
    TreeSet<String> out = new TreeSet<>();
    try (JarFile file = new JarFile(jar.toFile())) {
      for (JarEntry e : Collections.list(file.entries())) {
        String name = e.getName();
        if (!name.startsWith("net/minecraft/world/entity/") || !name.endsWith(".class")) {
          continue;
        }
        Class<?> c =
            Class.forName(
                name.substring(0, name.length() - ".class".length()).replace('/', '.'),
                false,
                Goal.class.getClassLoader());
        if (Goal.class.isAssignableFrom(c)
            && c != WrappedGoal.class
            && !c.isAnonymousClass()
            && !Modifier.isAbstract(c.getModifiers())) {
          out.add(c.getSimpleName());
        }
      }
    }
    return out;
  }
}
