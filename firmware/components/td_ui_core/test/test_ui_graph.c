#include <math.h>
#include <stdio.h>
#include <string.h>
#include "cJSON.h"
#include "unity.h"
#include "ui_graph.h"

/* schema/live/graph-vectors.json, embedded by the test app with a NUL after it. */
extern const char graph_vectors_start[] asm("_binary_graph_vectors_json_start");

TEST_CASE("graph: the ceiling is 1, 2 or 5 times a power of ten", "[ui_graph]")
{
    TEST_ASSERT_EQUAL_DOUBLE(1.0, ui_graph_ceiling(1.0));
    TEST_ASSERT_EQUAL_DOUBLE(2.0, ui_graph_ceiling(1.01));
    TEST_ASSERT_EQUAL_DOUBLE(50.0, ui_graph_ceiling(37.0));
    TEST_ASSERT_EQUAL_DOUBLE(100.0, ui_graph_ceiling(99.9));
    TEST_ASSERT_EQUAL_DOUBLE(0.5, ui_graph_ceiling(0.37));
}

TEST_CASE("graph: every shared vector places its points as the UI preview does", "[ui_graph]")
{
    cJSON *root = cJSON_Parse(graph_vectors_start);
    TEST_ASSERT_NOT_NULL(root);
    const cJSON *cases = cJSON_GetObjectItemCaseSensitive(root, "cases");
    TEST_ASSERT_TRUE(cJSON_GetArraySize(cases) >= 10);
    const cJSON *c = NULL;
    cJSON_ArrayForEach(c, cases)
    {
        const char *name = cJSON_GetObjectItemCaseSensitive(c, "name")->valuestring;
        const cJSON *list = cJSON_GetObjectItemCaseSensitive(c, "samples");
        double samples[64];
        uint8_t count = 0;
        const cJSON *v = NULL;
        cJSON_ArrayForEach(v, list)
        {
            samples[count++] = cJSON_IsNull(v) ? NAN : v->valuedouble;
        }
        const cJSON *unit = cJSON_GetObjectItemCaseSensitive(c, "unit");
        const bool percent = cJSON_IsString(unit) && strcmp(unit->valuestring, "%") == 0;
        const uint8_t cap = (uint8_t)cJSON_GetObjectItemCaseSensitive(c, "cap")->valueint;
        const uint8_t skip = count > cap ? count - cap : 0;
        const ui_graph_range_t range = ui_graph_range(samples + skip, count - skip, percent);
        const cJSON *limits = cJSON_GetObjectItemCaseSensitive(c, "range");
        TEST_ASSERT_EQUAL_DOUBLE_MESSAGE(cJSON_GetArrayItem(limits, 0)->valuedouble, range.lo, name);
        TEST_ASSERT_EQUAL_DOUBLE_MESSAGE(cJSON_GetArrayItem(limits, 1)->valuedouble, range.hi, name);
        ui_graph_point_t points[64];
        const uint8_t n = ui_graph_points(samples, count, cap,
                                          (int16_t)cJSON_GetObjectItemCaseSensitive(c, "w")->valueint,
                                          (int16_t)cJSON_GetObjectItemCaseSensitive(c, "h")->valueint, percent, points);
        const cJSON *expected = cJSON_GetObjectItemCaseSensitive(c, "points");
        uint8_t i = 0;
        bool starts_run = true;
        const cJSON *p = NULL;
        cJSON_ArrayForEach(p, expected)
        {
            if (cJSON_IsNull(p)) {
                starts_run = true;
                continue;
            }
            char message[96];
            snprintf(message, sizeof message, "%s point %u", name, i);
            TEST_ASSERT_TRUE_MESSAGE(i < n, message);
            TEST_ASSERT_EQUAL_INT16_MESSAGE(cJSON_GetArrayItem(p, 0)->valueint, points[i].x, message);
            TEST_ASSERT_EQUAL_INT16_MESSAGE(cJSON_GetArrayItem(p, 1)->valueint, points[i].y, message);
            TEST_ASSERT_EQUAL_INT_MESSAGE(starts_run, points[i].starts_run, message);
            i++;
            starts_run = false;
        }
        TEST_ASSERT_EQUAL_INT_MESSAGE(i, n, name);
    }
    cJSON_Delete(root);
}
