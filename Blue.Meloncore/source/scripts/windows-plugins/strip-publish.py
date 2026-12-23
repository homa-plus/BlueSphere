"""Removes the Maven Central publishing setup (not resolvable, not needed for a jar) from the
build.gradle.kts given as argument."""
import sys
p = sys.argv[1]
lines = open(p, encoding="utf-8").read().split("\n")
out, skip, depth = [], False, 0
for line in lines:
    s = line.strip()
    if s in ("alias(libs.plugins.publish)", "plugin<com.vanniktech.maven.publish.MavenPublishPlugin>()"):
        continue
    if s in ("mavenPublishing {", "signing {"):
        skip, depth = True, 0
    if skip:
        depth += line.count("{") - line.count("}")
        if depth == 0:
            skip = False
        continue
    out.append(line)
open(p, "w", encoding="utf-8").write("\n".join(out))
